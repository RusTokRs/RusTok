//! Verified admission ledger for completed static distribution builds.
//!
//! Admission records a release candidate that deployment tooling may consume.
//! It never mutates the running process or the active module runtime projection.

use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryResult, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;
use crate::{
    ControlPlaneInfrastructure, ModuleCommandContext, ModuleStaticDistributionBuild,
    ModuleStaticDistributionBuildEvidence, ModuleStaticDistributionBuildStatus,
    ModuleStaticDistributionCompletionCommand, ModuleStaticDistributionCompletionOutcome,
    ModuleStaticDistributionItem, ModuleStaticPromotionError, ModuleStaticPromotionStatus,
    data::uuid_from_row,
    distribution::{
        load_build, load_distribution_state, module_static_distribution_composition_digest,
    },
    installation::valid_digest,
    promotion::{
        digest_json, load_platform_build_evidence, load_promotion, valid_cas_source_reference,
        valid_reference, validate_promotion_review,
    },
};

const DISTRIBUTION_RELEASE_STATE_ID: &str = "current";
const MAX_POLICY_REVISION_BYTES: usize = 128;
const MAX_VERIFIER_IDENTITY_BYTES: usize = 256;
const MAX_REASON_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStaticDistributionReleaseStatus {
    Admitted,
    Active,
    Superseded,
    Revoked,
}

impl ModuleStaticDistributionReleaseStatus {
    fn parse(value: &str) -> Result<Self, ModuleStaticDistributionReleaseError> {
        match value {
            "admitted" => Ok(Self::Admitted),
            "active" => Ok(Self::Active),
            "superseded" => Ok(Self::Superseded),
            "revoked" => Ok(Self::Revoked),
            _ => Err(ModuleStaticDistributionReleaseError::Store(
                "static distribution release status is invalid".to_string(),
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionReleaseAdmission {
    pub verifier_identity: String,
    pub policy_revision: String,
    pub evidence_reference: String,
    pub evidence_digest: String,
    pub signature_verified: bool,
    pub provenance_verified: bool,
    pub sbom_verified: bool,
    pub test_evidence_verified: bool,
    pub dependency_policy_verified: bool,
}

impl ModuleStaticDistributionReleaseAdmission {
    pub(crate) fn admitted(&self) -> bool {
        self.signature_verified
            && self.provenance_verified
            && self.sbom_verified
            && self.test_evidence_verified
            && self.dependency_policy_verified
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionReleaseVerificationRequest {
    pub build: ModuleStaticDistributionBuild,
    pub policy_revision: String,
}

/// Failure of a [`ModuleStaticDistributionReleaseVerifier`] port. A
/// completed verification reports its verdict inside
/// [`ModuleStaticDistributionReleaseAdmission`]; this error means the
/// verification could not be performed.
#[derive(Debug, Error)]
pub enum ModuleStaticDistributionReleaseVerifyError {
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Store(String),
}

#[async_trait]
pub trait ModuleStaticDistributionReleaseVerifier: Send + Sync {
    async fn verify(
        &self,
        request: ModuleStaticDistributionReleaseVerificationRequest,
    ) -> Result<ModuleStaticDistributionReleaseAdmission, ModuleStaticDistributionReleaseVerifyError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionAdmissionCommand {
    pub distribution_build_id: Uuid,
    pub expected_release_revision: u64,
    pub verification_policy_revision: String,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionRevocationCommand {
    pub distribution_release_id: Uuid,
    pub expected_release_revision: u64,
    pub policy_revision: String,
    pub reason: String,
    pub context: ModuleCommandContext,
}

#[async_trait]
pub trait ModuleStaticDistributionReleaseAuthorizer: Send + Sync {
    /// Acquire platform actor/policy authority on the supplied owner
    /// transaction before release/build locks or receipt reads. Admission
    /// calls this before external verification and again on the write transaction.
    async fn authorize_admission(
        &self,
        transaction: &DatabaseTransaction,
        command: &ModuleStaticDistributionAdmissionCommand,
    ) -> Result<(), ModuleStaticDistributionReleaseError>;

    async fn authorize_revocation(
        &self,
        transaction: &DatabaseTransaction,
        command: &ModuleStaticDistributionRevocationCommand,
    ) -> Result<(), ModuleStaticDistributionReleaseError>;

    /// Recheck time-bounded authority after lock waits and writes on the
    /// exact transaction, including a replay that would not mutate state.
    async fn ensure_admission_authority_at_commit(
        &self,
        transaction: &DatabaseTransaction,
        command: &ModuleStaticDistributionAdmissionCommand,
    ) -> Result<(), ModuleStaticDistributionReleaseError>;

    async fn ensure_revocation_authority_at_commit(
        &self,
        transaction: &DatabaseTransaction,
        command: &ModuleStaticDistributionRevocationCommand,
    ) -> Result<(), ModuleStaticDistributionReleaseError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionReleaseState {
    pub revision: u64,
    pub active_release_id: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionRelease {
    pub distribution_release_id: Uuid,
    pub distribution_build_id: Uuid,
    /// Immutable active-release observation at admission, not rollback authority.
    pub predecessor_release_id: Option<Uuid>,
    pub release_revision: u64,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub evidence: ModuleStaticDistributionBuildEvidence,
    pub status: ModuleStaticDistributionReleaseStatus,
    pub admitted_by: Uuid,
    pub admitted_at: chrono::DateTime<chrono::Utc>,
    pub activated_at: Option<chrono::DateTime<chrono::Utc>>,
    pub superseded_at: Option<chrono::DateTime<chrono::Utc>>,
    pub revoked_by: Option<Uuid>,
    pub revoked_at: Option<chrono::DateTime<chrono::Utc>>,
    pub revocation_reason: Option<String>,
    pub revocation_policy_revision: Option<String>,
    pub verified_at: chrono::DateTime<chrono::Utc>,
    pub admission: ModuleStaticDistributionReleaseAdmission,
    pub items: Vec<ModuleStaticDistributionItem>,
}

/// Exact immutable bundle identity that an installer may consume.
///
/// The installer never derives this projection from transport input. The
/// release owner resolves it from the admitted current release ledger and the
/// deployment owner revalidates it before mutation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionInstallBinding {
    pub preparation_id: Uuid,
    pub distribution_release_id: Uuid,
    pub bundle_reference: String,
    pub bundle_root_digest: String,
    pub role_set_digest: String,
    pub roles: Vec<crate::ModuleStaticDistributionRoleArtifact>,
}

/// Resolves one installer binding from the sole static-distribution owner.
/// Superseded and revoked releases are intentionally ineligible for a new
/// installation even though their immutable bytes may be retained for an
/// already-running recovery operation.
pub async fn resolve_static_distribution_install_binding(
    db: &DatabaseConnection,
    distribution_release_id: Uuid,
) -> Result<ModuleStaticDistributionInstallBinding, ModuleStaticDistributionReleaseError> {
    if distribution_release_id.is_nil() {
        return Err(ModuleStaticDistributionReleaseError::InvalidCommand);
    }
    let transaction = crate::backend::begin_fenced_transaction(db)
        .await
        .map_err(store_error)?;
    crate::backend::set_platform_scope(&transaction)
        .await
        .map_err(store_error)?;
    let release = load_current_install_release(&transaction, distribution_release_id).await?;
    let binding = install_binding_from_release(&release);
    transaction.commit().await.map_err(store_error)?;
    Ok(binding)
}

/// Shared current-release selection for the existing installer and exact
/// imported-bootstrap readback; callers hold their owner transaction.
pub(crate) async fn load_current_install_release(
    transaction: &DatabaseTransaction,
    distribution_release_id: Uuid,
) -> Result<ModuleStaticDistributionRelease, ModuleStaticDistributionReleaseError> {
    if distribution_release_id.is_nil() {
        return Err(ModuleStaticDistributionReleaseError::InvalidCommand);
    }
    let state = lock_release_state(transaction).await?;
    let release = load_release_record(transaction, distribution_release_id, true).await?;
    let selectable = (release.status == ModuleStaticDistributionReleaseStatus::Admitted
        && release.release_revision == state.revision)
        || (release.status == ModuleStaticDistributionReleaseStatus::Active
            && state.active_release_id == Some(distribution_release_id));
    if !selectable {
        return Err(ModuleStaticDistributionReleaseError::InstallReleaseNotCurrent);
    }
    if !release.admission.admitted() {
        return Err(ModuleStaticDistributionReleaseError::InstallReleaseNotCurrent);
    }
    release.evidence.validate().map_err(distribution_error)?;
    Ok(release)
}

pub(crate) fn install_binding_from_release(
    release: &ModuleStaticDistributionRelease,
) -> ModuleStaticDistributionInstallBinding {
    ModuleStaticDistributionInstallBinding {
        preparation_id: release.distribution_build_id,
        distribution_release_id: release.distribution_release_id,
        bundle_reference: release.evidence.bundle_reference.clone(),
        bundle_root_digest: release.evidence.bundle_root_digest.clone(),
        role_set_digest: release.evidence.role_set_digest.clone(),
        roles: release.evidence.roles.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionAdmissionReceipt {
    pub distribution_release_id: Uuid,
    pub release_revision: u64,
    pub created: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionRevocationReceipt {
    pub distribution_release_id: Uuid,
    pub release_state_revision: u64,
    pub was_active: bool,
    pub created: bool,
}

#[derive(Clone)]
pub struct SeaOrmModuleStaticDistributionReleaseService<A, V> {
    db: DatabaseConnection,
    authorizer: A,
    verifier: V,
    infrastructure: ControlPlaneInfrastructure,
}

impl<A, V> SeaOrmModuleStaticDistributionReleaseService<A, V>
where
    A: ModuleStaticDistributionReleaseAuthorizer,
    V: ModuleStaticDistributionReleaseVerifier,
{
    pub(crate) fn with_infrastructure(
        db: DatabaseConnection,
        authorizer: A,
        verifier: V,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            authorizer,
            verifier,
            infrastructure,
        }
    }

    pub async fn admit(
        &self,
        command: ModuleStaticDistributionAdmissionCommand,
    ) -> Result<ModuleStaticDistributionAdmissionReceipt, ModuleStaticDistributionReleaseError>
    {
        validate_admission_command(&command)?;
        let request_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        // Preflight identity/authority and exact historical replay before
        // spending external verifier work. Do not retain locks across I/O.
        let preflight = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&preflight)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_admission(&preflight, &command)
            .await?;
        if let Some(receipt) =
            load_admission_operation(&preflight, &command.context, &request_digest).await?
        {
            self.authorizer
                .ensure_admission_authority_at_commit(&preflight, &command)
                .await?;
            preflight.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }
        let observed_release_state = load_release_state(&preflight, false).await?;
        if observed_release_state.revision != command.expected_release_revision {
            // The same command may have committed between the receipt and
            // state reads in this READ COMMITTED preflight.
            if let Some(receipt) =
                load_admission_operation(&preflight, &command.context, &request_digest).await?
            {
                self.authorizer
                    .ensure_admission_authority_at_commit(&preflight, &command)
                    .await?;
                preflight.commit().await.map_err(store_error)?;
                return Ok(receipt);
            }
            return Err(ModuleStaticDistributionReleaseError::RevisionConflict {
                expected: command.expected_release_revision,
                current: observed_release_state.revision,
            });
        }
        let observed_distribution_state = load_distribution_state(&preflight, false)
            .await
            .map_err(distribution_error)?;
        if observed_distribution_state.current_build_id != Some(command.distribution_build_id) {
            return Err(ModuleStaticDistributionReleaseError::BuildIsNotCurrent);
        }
        let verified_build = load_build(&preflight, command.distribution_build_id)
            .await
            .map_err(distribution_error)?;
        ensure_build_ready(&verified_build)?;
        if verified_build.preparation_source
            != crate::ModuleStaticDistributionPreparationSource::Built
        {
            // Signed fresh-target preparations are admitted atomically by
            // the bootstrap owner, never by the normal build admission path.
            return Err(ModuleStaticDistributionReleaseError::BuildNotSucceeded);
        }
        if observed_distribution_state.revision != verified_build.composition_revision {
            return Err(ModuleStaticDistributionReleaseError::BuildIsNotCurrent);
        }
        self.authorizer
            .ensure_admission_authority_at_commit(&preflight, &command)
            .await?;
        preflight.commit().await.map_err(store_error)?;
        let verification_request = ModuleStaticDistributionReleaseVerificationRequest {
            build: verified_build.clone(),
            policy_revision: command.verification_policy_revision.clone(),
        };
        let admission = self
            .verifier
            .verify(verification_request)
            .await
            .map_err(ModuleStaticDistributionReleaseError::VerificationFailed)?;
        validate_admission(&admission, &command.verification_policy_revision)?;

        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_admission(&transaction, &command)
            .await?;
        if let Some(receipt) =
            reserve_admission_operation(&transaction, &command.context, &request_digest).await?
        {
            self.authorizer
                .ensure_admission_authority_at_commit(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }
        let distribution_state = load_distribution_state(&transaction, true)
            .await
            .map_err(distribution_error)?;
        if distribution_state.current_build_id != Some(command.distribution_build_id)
            || distribution_state.revision != verified_build.composition_revision
        {
            return Err(ModuleStaticDistributionReleaseError::BuildIsNotCurrent);
        }
        lock_build_for_admission(&transaction, command.distribution_build_id).await?;
        let current_build = load_build(&transaction, command.distribution_build_id)
            .await
            .map_err(distribution_error)?;
        if current_build != verified_build {
            return Err(ModuleStaticDistributionReleaseError::BuildEvidenceChanged);
        }
        revalidate_promotions(&transaction, &current_build).await?;
        let release_state = lock_release_state(&transaction).await?;
        if release_state.revision != command.expected_release_revision {
            return Err(ModuleStaticDistributionReleaseError::RevisionConflict {
                expected: command.expected_release_revision,
                current: release_state.revision,
            });
        }
        ensure_no_static_transition_in_progress(&transaction).await?;
        let release_revision = release_state
            .revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionReleaseError::RevisionOverflow)?;
        let distribution_release_id = self.infrastructure.new_id();
        let admitted_at = self.infrastructure.now();
        let current_evidence = current_build
            .result
            .as_ref()
            .ok_or(ModuleStaticDistributionReleaseError::BuildNotSucceeded)?;
        insert_release(
            &transaction,
            ModuleStaticDistributionReleaseInsert {
                distribution_release_id,
                predecessor_release_id: release_state.active_release_id,
                release_revision,
                actor_id: command.context.actor_id,
                admitted_at: admitted_at.to_owned(),
                distribution_build_id: current_build.distribution_build_id,
                composition_revision: current_build.composition_revision,
                composition_digest: &current_build.composition_digest,
                evidence: current_evidence,
            },
        )
        .await?;
        insert_admission(
            &transaction,
            self.infrastructure.new_id(),
            distribution_release_id,
            &admission,
            admitted_at,
        )
        .await?;
        advance_release_state_optional(
            &transaction,
            release_state.revision,
            release_revision,
            release_state.active_release_id,
        )
        .await?;
        complete_admission_operation(
            &transaction,
            command.context.idempotency_key,
            distribution_release_id,
            release_revision,
        )
        .await?;
        let evidence = current_build
            .result
            .as_ref()
            .ok_or(ModuleStaticDistributionReleaseError::BuildNotSucceeded)?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &command.context,
                    DomainEvent::ModuleStaticDistributionReleaseAdmitted {
                        distribution_release_id,
                        predecessor_release_id: release_state.active_release_id,
                        distribution_build_id: command.distribution_build_id,
                        release_revision,
                        composition_revision: current_build.composition_revision,
                        composition_digest: current_build.composition_digest,
                        bundle_root_digest: evidence.bundle_root_digest.clone(),
                        role_set_digest: evidence.role_set_digest.clone(),
                        policy_revision: admission.policy_revision,
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        self.authorizer
            .ensure_admission_authority_at_commit(&transaction, &command)
            .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(ModuleStaticDistributionAdmissionReceipt {
            distribution_release_id,
            release_revision,
            created: true,
        })
    }

    pub async fn revoke(
        &self,
        command: ModuleStaticDistributionRevocationCommand,
    ) -> Result<ModuleStaticDistributionRevocationReceipt, ModuleStaticDistributionReleaseError>
    {
        validate_revocation_command(&command)?;
        let request_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_revocation(&transaction, &command)
            .await?;
        if let Some(receipt) =
            reserve_revocation_operation(&transaction, &command.context, &request_digest).await?
        {
            self.authorizer
                .ensure_revocation_authority_at_commit(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }
        let release_state = lock_release_state(&transaction).await?;
        if release_state.revision != command.expected_release_revision {
            return Err(ModuleStaticDistributionReleaseError::RevisionConflict {
                expected: command.expected_release_revision,
                current: release_state.revision,
            });
        }
        let release =
            load_release_record(&transaction, command.distribution_release_id, true).await?;
        if release.status == ModuleStaticDistributionReleaseStatus::Revoked {
            return Err(ModuleStaticDistributionReleaseError::ReleaseAlreadyRevoked);
        }
        let was_active = release.status == ModuleStaticDistributionReleaseStatus::Active;
        if was_active && release_state.active_release_id != Some(command.distribution_release_id) {
            return Err(ModuleStaticDistributionReleaseError::ActiveReleaseConflict);
        }
        revoke_release(
            &transaction,
            command.distribution_release_id,
            command.context.actor_id,
            &command.reason,
            &command.policy_revision,
        )
        .await?;
        crate::distribution_rollout::revoke_rollouts_for_release(
            &transaction,
            &self.infrastructure,
            command.distribution_release_id,
            &release_state,
            &command.context,
            &command.policy_revision,
        )
        .await
        .map_err(|error| ModuleStaticDistributionReleaseError::Store(error.to_string()))?;
        let release_state_revision = release_state
            .revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionReleaseError::RevisionOverflow)?;
        advance_release_state_optional(
            &transaction,
            release_state.revision,
            release_state_revision,
            if was_active {
                None
            } else {
                release_state.active_release_id
            },
        )
        .await?;
        complete_revocation_operation(
            &transaction,
            command.context.idempotency_key,
            command.distribution_release_id,
            release_state_revision,
            was_active,
        )
        .await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &command.context,
                    DomainEvent::ModuleStaticDistributionReleaseRevoked {
                        distribution_release_id: command.distribution_release_id,
                        distribution_build_id: release.distribution_build_id,
                        release_state_revision,
                        was_active,
                        policy_revision: command.policy_revision.clone(),
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        self.authorizer
            .ensure_revocation_authority_at_commit(&transaction, &command)
            .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(ModuleStaticDistributionRevocationReceipt {
            distribution_release_id: command.distribution_release_id,
            release_state_revision,
            was_active,
            created: true,
        })
    }

    pub async fn current_state(
        &self,
    ) -> Result<ModuleStaticDistributionReleaseState, ModuleStaticDistributionReleaseError> {
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let state = load_release_state(&tx, false).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(state)
    }

    pub async fn load_release(
        &self,
        distribution_release_id: Uuid,
    ) -> Result<ModuleStaticDistributionRelease, ModuleStaticDistributionReleaseError> {
        if distribution_release_id.is_nil() {
            return Err(ModuleStaticDistributionReleaseError::InvalidCommand);
        }
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let release = load_release_record(&tx, distribution_release_id, false).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(release)
    }
}

#[derive(Debug, Error)]
pub enum ModuleStaticDistributionReleaseError {
    #[error("static distribution release command is invalid")]
    InvalidCommand,
    #[error("static distribution release command was not authorized")]
    AuthorizationDenied,
    #[error("static distribution release verification failed: {0}")]
    VerificationFailed(#[from] ModuleStaticDistributionReleaseVerifyError),
    #[error("static distribution release verification decision was not admitted")]
    VerificationDenied,
    #[error("static distribution build is not successfully completed")]
    BuildNotSucceeded,
    #[error("static distribution build is no longer the current desired composition")]
    BuildIsNotCurrent,
    #[error("static distribution build evidence changed after verification")]
    BuildEvidenceChanged,
    #[error("a selected promotion no longer matches approved release/build evidence")]
    PromotionEvidenceChanged,
    #[error("static distribution build already has a release")]
    BuildAlreadyActivated,
    #[error("static distribution release head no longer identifies an active release")]
    ActiveReleaseConflict,
    #[error("static distribution rollback target must be the non-revoked direct predecessor")]
    RollbackTargetInvalid,
    #[error("static distribution release is already revoked")]
    ReleaseAlreadyRevoked,
    #[error("static distribution release was not found")]
    ReleaseNotFound,
    #[error("static distribution installer selection is not the current admitted release")]
    InstallReleaseNotCurrent,
    #[error("static distribution bootstrap import requires an empty owner ledger")]
    BootstrapLedgerNotFresh,
    #[error(
        "static distribution release revision conflict: expected {expected}, current {current}"
    )]
    RevisionConflict { expected: u64, current: u64 },
    #[error("static distribution revision conflict: expected {expected}, current {current}")]
    DistributionRevisionConflict { expected: u64, current: u64 },
    #[error("static distribution release revision overflowed")]
    RevisionOverflow,
    #[error("static distribution release idempotency conflict")]
    IdempotencyConflict,
    #[error("a static distribution rollout or recovery is already in progress")]
    TransitionInProgress,
    #[error("static distribution release store error: {0}")]
    Store(String),
}

fn validate_admission_command(
    command: &ModuleStaticDistributionAdmissionCommand,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    if command.distribution_build_id.is_nil()
        || !valid_platform_command_context(&command.context)
        || command.verification_policy_revision.trim().is_empty()
        || command.verification_policy_revision.trim() != command.verification_policy_revision
        || command.verification_policy_revision.len() > MAX_POLICY_REVISION_BYTES
        || command
            .verification_policy_revision
            .chars()
            .any(char::is_control)
    {
        return Err(ModuleStaticDistributionReleaseError::InvalidCommand);
    }
    Ok(())
}

fn validate_revocation_command(
    command: &ModuleStaticDistributionRevocationCommand,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    if command.distribution_release_id.is_nil()
        || command.expected_release_revision == 0
        || !valid_platform_command_context(&command.context)
        || !valid_policy_revision(&command.policy_revision)
        || !valid_reason(&command.reason)
    {
        return Err(ModuleStaticDistributionReleaseError::InvalidCommand);
    }
    Ok(())
}

fn valid_platform_command_context(context: &ModuleCommandContext) -> bool {
    context.tenant_id.is_none() && context.validate().is_ok()
}

fn valid_policy_revision(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= MAX_POLICY_REVISION_BYTES
        && !value.chars().any(char::is_control)
}

async fn ensure_no_static_transition_in_progress(
    transaction: &DatabaseTransaction,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let row = transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            "SELECT state.desired_rollout_id, rollout.rollout_id, rollout.status
         FROM module_static_distribution_rollout_state AS state
         LEFT JOIN module_static_distribution_rollouts AS rollout
           ON rollout.rollout_id = state.desired_rollout_id
         WHERE state.state_id = 'current'"
                .to_string(),
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| store_error("static rollout state is missing"))?;
    let desired = optional_uuid_from_row(&row, "desired_rollout_id", backend)?;
    let actual = optional_uuid_from_row(&row, "rollout_id", backend)?;
    let status: Option<String> = row.try_get("", "status").map_err(store_error)?;
    match (desired, actual, status.as_deref()) {
        (None, None, None) => Ok(()),
        (Some(desired), Some(actual), Some(status)) if desired == actual && !desired.is_nil() => {
            match status {
                "preparing" | "activating" => {
                    Err(ModuleStaticDistributionReleaseError::TransitionInProgress)
                }
                "converged" | "failed" | "degraded" | "superseded" => Ok(()),
                _ => Err(store_error(
                    "static rollout state has invalid desired status",
                )),
            }
        }
        _ => Err(store_error(
            "static rollout state has invalid desired identity",
        )),
    }
}

fn valid_reason(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= MAX_REASON_BYTES
        && !value.chars().any(char::is_control)
}

pub(crate) fn validate_admission(
    admission: &ModuleStaticDistributionReleaseAdmission,
    expected_policy_revision: &str,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    if admission.policy_revision != expected_policy_revision
        || !valid_policy_revision(&admission.policy_revision)
        || admission.verifier_identity.trim().is_empty()
        || admission.verifier_identity.trim() != admission.verifier_identity
        || admission.verifier_identity.len() > MAX_VERIFIER_IDENTITY_BYTES
        || admission.verifier_identity.chars().any(char::is_control)
        || !valid_reference(&admission.evidence_reference)
        || admission.evidence_reference.trim() != admission.evidence_reference
        || !valid_digest(&admission.evidence_digest)
        || !admission.admitted()
    {
        return Err(ModuleStaticDistributionReleaseError::VerificationDenied);
    }
    Ok(())
}

fn ensure_build_ready(
    build: &ModuleStaticDistributionBuild,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let evidence = build
        .result
        .as_ref()
        .ok_or(ModuleStaticDistributionReleaseError::BuildNotSucceeded)?;
    evidence
        .validate()
        .map_err(|_| ModuleStaticDistributionReleaseError::BuildNotSucceeded)?;
    if build.distribution_build_id.is_nil()
        || build
            .predecessor_build_id
            .is_some_and(|value| value.is_nil() || value == build.distribution_build_id)
        || build.composition_revision == 0
        || !valid_digest(&build.composition_digest)
        || !valid_cas_source_reference(
            &build.platform_source_reference,
            &build.platform_source_digest,
        )
        || !valid_digest(&build.toolchain_digest)
        || !valid_reference(&build.build_target)
        || build.build_target.trim() != build.build_target
        || build.status != ModuleStaticDistributionBuildStatus::Succeeded
        || build.failure.is_some()
        || build.requested_by.is_nil()
        || (build.preparation_source == crate::ModuleStaticDistributionPreparationSource::Built
            && (build.attempt_count == 0
                || build.active_claim_id.is_none_or(|value| value.is_nil())
                || build.claimed_by.as_deref().is_none_or(|value| {
                    value.trim().is_empty()
                        || value.trim() != value
                        || value.chars().any(char::is_control)
                })
                || build.bootstrap_receipt_digest.is_some()))
        || (build.preparation_source
            == crate::ModuleStaticDistributionPreparationSource::SignedBootstrap
            && (build.attempt_count != 0
                || build.active_claim_id.is_some()
                || build.claimed_by.is_some()
                || build
                    .bootstrap_receipt_digest
                    .as_deref()
                    .is_none_or(|value| !valid_digest(value))))
        || build
            .completion_digest
            .as_deref()
            .is_none_or(|value| !valid_digest(value))
    {
        return Err(ModuleStaticDistributionReleaseError::BuildNotSucceeded);
    }
    for (reference, digest) in [
        (&evidence.bundle_reference, &evidence.bundle_root_digest),
        (&evidence.sbom_reference, &evidence.sbom_digest),
        (&evidence.provenance_reference, &evidence.provenance_digest),
        (&evidence.signature_reference, &evidence.signature_digest),
        (
            &evidence.test_evidence_reference,
            &evidence.test_evidence_digest,
        ),
    ] {
        if !valid_reference(reference) || reference.trim() != reference || !valid_digest(digest) {
            return Err(ModuleStaticDistributionReleaseError::BuildNotSucceeded);
        }
    }
    let expected_composition_digest = module_static_distribution_composition_digest(
        &build.platform_source_reference,
        &build.platform_source_digest,
        &build.toolchain_digest,
        &build.build_target,
        &build.items,
    )
    .map_err(distribution_error)?;
    if build.composition_digest != expected_composition_digest {
        return Err(ModuleStaticDistributionReleaseError::BuildNotSucceeded);
    }
    if build.preparation_source == crate::ModuleStaticDistributionPreparationSource::Built {
        let completion_command = ModuleStaticDistributionCompletionCommand {
            claim_id: build
                .active_claim_id
                .ok_or(ModuleStaticDistributionReleaseError::BuildNotSucceeded)?,
            runner_id: build
                .claimed_by
                .clone()
                .ok_or(ModuleStaticDistributionReleaseError::BuildNotSucceeded)?,
            distribution_build_id: build.distribution_build_id,
            composition_revision: build.composition_revision,
            composition_digest: build.composition_digest.clone(),
            outcome: ModuleStaticDistributionCompletionOutcome::Succeeded {
                evidence: Box::new(evidence.clone()),
            },
        };
        let expected_completion_digest =
            digest_json(&completion_command).map_err(promotion_error)?;
        if build.completion_digest.as_deref() != Some(expected_completion_digest.as_str()) {
            return Err(ModuleStaticDistributionReleaseError::BuildNotSucceeded);
        }
    } else if build.completion_digest != build.bootstrap_receipt_digest {
        return Err(ModuleStaticDistributionReleaseError::BuildNotSucceeded);
    }
    Ok(())
}

fn ensure_release_matches_build(
    release: &ModuleStaticDistributionRelease,
    build: &ModuleStaticDistributionBuild,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let evidence = build
        .result
        .as_ref()
        .ok_or(ModuleStaticDistributionReleaseError::BuildNotSucceeded)?;
    if release.distribution_build_id != build.distribution_build_id
        || release.composition_revision != build.composition_revision
        || release.composition_digest != build.composition_digest
        || release.evidence != *evidence
    {
        return Err(ModuleStaticDistributionReleaseError::BuildEvidenceChanged);
    }
    Ok(())
}

async fn revalidate_promotions(
    transaction: &DatabaseTransaction,
    build: &ModuleStaticDistributionBuild,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    if build.preparation_source == crate::ModuleStaticDistributionPreparationSource::SignedBootstrap
    {
        return Ok(());
    }
    for item in &build.items {
        let promotion = load_promotion(transaction, item.promotion_id)
            .await
            .map_err(promotion_evidence_error)?;
        if promotion.status != ModuleStaticPromotionStatus::Approved
            || promotion.revision != item.promotion_revision
            || promotion.release_id != item.release_id
            || promotion.module_slug != item.module_slug
            || promotion.module_version != item.module_version
            || promotion.cargo_package != item.cargo_package
            || promotion.entry_type != item.entry_type
            || promotion.source_reference != item.source_reference
            || promotion.source_digest != item.source_digest
            || promotion.dependency_lock_digest != item.dependency_lock_digest
        {
            return Err(ModuleStaticDistributionReleaseError::PromotionEvidenceChanged);
        }
        validate_promotion_review(transaction, &promotion)
            .await
            .map_err(promotion_evidence_error)?;
        let pinned = load_platform_build_evidence(transaction, &promotion.release_id)
            .await
            .map_err(promotion_evidence_error)?;
        if pinned.publish_request_id != promotion.publish_request_id
            || pinned.module_slug != promotion.module_slug
            || pinned.module_version != promotion.module_version
            || pinned.cargo_package != promotion.cargo_package
            || pinned.entry_type != promotion.entry_type
            || pinned.source_reference != promotion.source_reference
            || pinned.source_digest != promotion.source_digest
            || pinned.dependency_lock_digest != promotion.dependency_lock_digest
        {
            return Err(ModuleStaticDistributionReleaseError::PromotionEvidenceChanged);
        }
    }
    Ok(())
}

async fn lock_build_for_admission(
    transaction: &DatabaseTransaction,
    distribution_build_id: Uuid,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT status FROM module_static_distribution_builds
                 WHERE distribution_build_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(distribution_build_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionReleaseError::BuildNotSucceeded)?;
    let status: String = row.try_get("", "status").map_err(store_error)?;
    if status != "succeeded" {
        return Err(ModuleStaticDistributionReleaseError::BuildNotSucceeded);
    }
    Ok(())
}

pub(crate) struct ModuleStaticDistributionReleaseInsert<'a> {
    pub distribution_release_id: Uuid,
    pub predecessor_release_id: Option<Uuid>,
    pub release_revision: u64,
    pub actor_id: Uuid,
    pub admitted_at: chrono::DateTime<chrono::Utc>,
    pub distribution_build_id: Uuid,
    pub composition_revision: u64,
    pub composition_digest: &'a str,
    pub evidence: &'a ModuleStaticDistributionBuildEvidence,
}

pub(crate) async fn insert_release(
    transaction: &DatabaseTransaction,
    insert: ModuleStaticDistributionReleaseInsert<'_>,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let ModuleStaticDistributionReleaseInsert {
        distribution_release_id,
        predecessor_release_id,
        release_revision,
        actor_id,
        admitted_at,
        distribution_build_id,
        composition_revision,
        composition_digest,
        evidence,
    } = insert;
    let role_artifacts_json = serde_json::to_string(&evidence.roles)
        .map_err(|error| ModuleStaticDistributionReleaseError::Store(error.to_string()))?;
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_releases
                 (distribution_release_id, distribution_build_id, predecessor_release_id,
                  release_revision, composition_revision, composition_digest,
                  bundle_reference, bundle_root_digest, role_set_digest, role_artifacts_json,
                  sbom_reference, sbom_digest, provenance_reference, provenance_digest,
                  signature_reference, signature_digest, test_evidence_reference, test_evidence_digest,
                  status, admitted_by, admitted_at, activated_at)
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {},
                         'admitted', {}, {}, NULL)
                 ON CONFLICT (distribution_build_id) DO NOTHING",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.placeholder(9),
                backend.placeholder(10),
                backend.placeholder(11),
                backend.placeholder(12),
                backend.placeholder(13),
                backend.placeholder(14),
                backend.placeholder(15),
                backend.placeholder(16),
                backend.placeholder(17),
                backend.placeholder(18),
                backend.placeholder(19),
                backend.placeholder(20),
            ),
            vec![
                backend.uuid_value(distribution_release_id),
                backend.uuid_value(distribution_build_id),
                backend.optional_uuid_value(predecessor_release_id),
                revision_value(release_revision)?,
                revision_value(composition_revision)?,
                composition_digest.to_owned().into(),
                evidence.bundle_reference.clone().into(),
                evidence.bundle_root_digest.clone().into(),
                evidence.role_set_digest.clone().into(),
                role_artifacts_json.into(),
                evidence.sbom_reference.clone().into(),
                evidence.sbom_digest.clone().into(),
                evidence.provenance_reference.clone().into(),
                evidence.provenance_digest.clone().into(),
                evidence.signature_reference.clone().into(),
                evidence.signature_digest.clone().into(),
                evidence.test_evidence_reference.clone().into(),
                evidence.test_evidence_digest.clone().into(),
                backend.uuid_value(actor_id),
                backend.datetime_value(admitted_at),
            ],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::BuildAlreadyActivated);
    }
    Ok(())
}

pub(crate) async fn insert_admission(
    transaction: &DatabaseTransaction,
    admission_id: Uuid,
    distribution_release_id: Uuid,
    admission: &ModuleStaticDistributionReleaseAdmission,
    verified_at: chrono::DateTime<chrono::Utc>,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_release_admissions
                 (admission_id, distribution_release_id, verifier_identity, policy_revision,
                  evidence_reference, evidence_digest, signature_verified,
                  provenance_verified, sbom_verified, test_evidence_verified,
                  dependency_policy_verified, verified_at)
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.placeholder(9),
                backend.placeholder(10),
                backend.placeholder(11),
                backend.placeholder(12),
            ),
            vec![
                backend.uuid_value(admission_id),
                backend.uuid_value(distribution_release_id),
                admission.verifier_identity.clone().into(),
                admission.policy_revision.clone().into(),
                admission.evidence_reference.clone().into(),
                admission.evidence_digest.clone().into(),
                admission.signature_verified.into(),
                admission.provenance_verified.into(),
                admission.sbom_verified.into(),
                admission.test_evidence_verified.into(),
                admission.dependency_policy_verified.into(),
                backend.datetime_value(verified_at),
            ],
        ))
        .await
        .map_err(store_error)?;
    Ok(())
}

async fn supersede_release(
    transaction: &DatabaseTransaction,
    distribution_release_id: Uuid,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_releases
                 SET status = 'superseded', superseded_at = {}
                 WHERE distribution_release_id = {} AND status = 'active'",
                backend.now_sql(),
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(distribution_release_id)],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::ActiveReleaseConflict);
    }
    Ok(())
}

/// Makes an admitted immutable release serving only after its rollout has
/// converged. Admission and serving selection are deliberately separate.
/// The rollout caller supplies its frozen, observed serving predecessor
/// after checking its exact release and rollout identity under both heads.
pub(crate) async fn commit_admitted_release(
    transaction: &DatabaseTransaction,
    expected_release_state_revision: u64,
    predecessor_release_id: Option<Uuid>,
    target_release_id: Uuid,
) -> Result<u64, ModuleStaticDistributionReleaseError> {
    let state = lock_release_state(transaction).await?;
    if state.revision != expected_release_state_revision
        || state.active_release_id != predecessor_release_id
    {
        return Err(ModuleStaticDistributionReleaseError::ActiveReleaseConflict);
    }
    let target = load_release_record(transaction, target_release_id, true).await?;
    if target.status != ModuleStaticDistributionReleaseStatus::Admitted
        || target.release_revision != expected_release_state_revision
    {
        return Err(ModuleStaticDistributionReleaseError::ActiveReleaseConflict);
    }
    if let Some(predecessor_release_id) = predecessor_release_id {
        supersede_release(transaction, predecessor_release_id).await?;
    }
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let activated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_releases
                 SET status = 'active', activated_at = {}
                 WHERE distribution_release_id = {} AND status = 'admitted'",
                backend.now_sql(),
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(target_release_id)],
        ))
        .await
        .map_err(store_error)?;
    if activated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::ActiveReleaseConflict);
    }
    let next_revision = state
        .revision
        .checked_add(1)
        .ok_or(ModuleStaticDistributionReleaseError::RevisionOverflow)?;
    advance_release_state(
        transaction,
        state.revision,
        next_revision,
        target_release_id,
    )
    .await?;
    Ok(next_revision)
}

/// Commits a converged retained-predecessor rollout as the serving release.
///
/// This does not create or rebuild a release. The immutable target release is
/// reselected only after the rollout owner has observed every exact role
/// assignment active. The release-head CAS and both status transitions share
/// this transaction. The rollout owner must validate the exact source and
/// its frozen direct-predecessor rollout; admission-time lineage is not
/// recovery authority.
pub(crate) async fn commit_recovery_release(
    transaction: &DatabaseTransaction,
    expected_release_state_revision: u64,
    from_release_id: Uuid,
    target_release_id: Uuid,
) -> Result<u64, ModuleStaticDistributionReleaseError> {
    let state = lock_release_state(transaction).await?;
    if state.revision != expected_release_state_revision
        || state.active_release_id != Some(from_release_id)
    {
        return Err(ModuleStaticDistributionReleaseError::ActiveReleaseConflict);
    }
    let from = load_release_record(transaction, from_release_id, true).await?;
    let target = load_release_record(transaction, target_release_id, true).await?;
    if from_release_id == target_release_id
        || from.status != ModuleStaticDistributionReleaseStatus::Active
        || target.status != ModuleStaticDistributionReleaseStatus::Superseded
    {
        return Err(ModuleStaticDistributionReleaseError::RollbackTargetInvalid);
    }
    supersede_release(transaction, from_release_id).await?;
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let activated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_releases
                 SET status = 'active', activated_at = {}, superseded_at = NULL
                 WHERE distribution_release_id = {} AND status = 'superseded'",
                backend.now_sql(),
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(target_release_id)],
        ))
        .await
        .map_err(store_error)?;
    if activated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::RollbackTargetInvalid);
    }
    let next_revision = state
        .revision
        .checked_add(1)
        .ok_or(ModuleStaticDistributionReleaseError::RevisionOverflow)?;
    advance_release_state(
        transaction,
        state.revision,
        next_revision,
        target_release_id,
    )
    .await?;
    Ok(next_revision)
}

async fn lock_release_state(
    transaction: &DatabaseTransaction,
) -> Result<ModuleStaticDistributionReleaseState, ModuleStaticDistributionReleaseError> {
    load_release_state(transaction, true).await
}

pub(crate) async fn load_release_state<C: ConnectionTrait>(
    connection: &C,
    lock_row: bool,
) -> Result<ModuleStaticDistributionReleaseState, ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let lock = if lock_row && backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT revision, active_release_id
                 FROM module_static_distribution_release_state WHERE state_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![DISTRIBUTION_RELEASE_STATE_ID.into()],
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            ModuleStaticDistributionReleaseError::Store(
                "static distribution release state is unavailable".to_string(),
            )
        })?;
    Ok(ModuleStaticDistributionReleaseState {
        revision: revision_from_row(&row, "revision", true)?,
        active_release_id: optional_uuid_from_row(&row, "active_release_id", backend)?,
    })
}

pub(crate) async fn advance_release_state(
    transaction: &DatabaseTransaction,
    expected_revision: u64,
    next_revision: u64,
    distribution_release_id: Uuid,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    advance_release_state_optional(
        transaction,
        expected_revision,
        next_revision,
        Some(distribution_release_id),
    )
    .await
}

pub(crate) async fn advance_release_state_optional(
    transaction: &DatabaseTransaction,
    expected_revision: u64,
    next_revision: u64,
    distribution_release_id: Option<Uuid>,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_release_state
                 SET revision = {}, active_release_id = {}, updated_at = {}
                 WHERE state_id = {} AND revision = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.now_sql(),
                backend.placeholder(3),
                backend.placeholder(4),
            ),
            vec![
                revision_value(next_revision)?,
                backend.optional_uuid_value(distribution_release_id),
                DISTRIBUTION_RELEASE_STATE_ID.into(),
                revision_value(expected_revision)?,
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        let current = load_release_state(transaction, false).await?;
        return Err(ModuleStaticDistributionReleaseError::RevisionConflict {
            expected: expected_revision,
            current: current.revision,
        });
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum ReleaseReceiptKind {
    Admit,
    Revoke,
}

impl ReleaseReceiptKind {
    fn name(self) -> &'static str {
        match self {
            Self::Admit => "admit",
            Self::Revoke => "revoke",
        }
    }
}

/// Common key and operation-specific receipt are one atomic owner record.
/// Read both in one statement; an orphan in either direction is corruption,
/// never a reason to synthesize a replacement receipt or repeat a mutation.
async fn load_release_operation<C: ConnectionTrait>(
    connection: &C,
    kind: ReleaseReceiptKind,
    context: &ModuleCommandContext,
    request_digest: &str,
) -> Result<Option<QueryResult>, ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let (table, other_table, revision, active) = match kind {
        ReleaseReceiptKind::Admit => (
            "module_static_distribution_admission_operations",
            "module_static_distribution_revocation_operations",
            "operation.release_revision",
            "NULL",
        ),
        ReleaseReceiptKind::Revoke => (
            "module_static_distribution_revocation_operations",
            "module_static_distribution_admission_operations",
            "operation.release_state_revision",
            "operation.was_active",
        ),
    };
    let key = backend.placeholder(1);
    let row = connection.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(), format!(
            "SELECT (common.idempotency_key IS NOT NULL) AS key_exists,
                    (operation.idempotency_key IS NOT NULL) AS operation_exists,
                    EXISTS (SELECT 1 FROM {other_table} other WHERE other.idempotency_key = {key}) AS conflicting_operation,
                    common.operation_kind, common.request_digest, common.actor_id, common.trace_id, common.correlation_id,
                    operation.request_digest AS operation_digest, operation.actor_id AS operation_actor,
                    operation.distribution_release_id, {revision} AS release_revision,
                    {active} AS was_active, (operation.completed_at IS NOT NULL) AS completed
             FROM (SELECT 1) AS sentinel
             LEFT JOIN module_static_distribution_release_idempotency_keys common ON common.idempotency_key = {key}
             LEFT JOIN {table} operation ON operation.idempotency_key = {key}"
        ), vec![backend.uuid_value(context.idempotency_key)],
    )).await.map_err(store_error)?.ok_or_else(|| store_error("release operation lookup returned no row"))?;
    let common_exists = backend
        .bool_from_row(&row, "key_exists")
        .map_err(store_error)?;
    let operation_exists = backend
        .bool_from_row(&row, "operation_exists")
        .map_err(store_error)?;
    if backend
        .bool_from_row(&row, "conflicting_operation")
        .map_err(store_error)?
    {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    match (common_exists, operation_exists) {
        (false, false) => return Ok(None),
        (true, true) => {}
        _ => return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict),
    }
    let stored_context = stored_release_command_context(&row, backend, context.idempotency_key)?;
    if row
        .try_get::<String>("", "operation_kind")
        .map_err(store_error)?
        != kind.name()
        || row
            .try_get::<String>("", "request_digest")
            .map_err(store_error)?
            != request_digest
        || row
            .try_get::<String>("", "operation_digest")
            .map_err(store_error)?
            != request_digest
        || !valid_platform_command_context(&stored_context)
        || stored_context.actor_id != context.actor_id
        || uuid_from_row(&row, "operation_actor", backend).map_err(store_error)? != context.actor_id
    {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(Some(row))
}

pub(crate) async fn try_reserve_release_idempotency_key(
    transaction: &DatabaseTransaction,
    operation_kind: &str,
    context: &ModuleCommandContext,
    request_digest: &str,
) -> Result<bool, ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_release_idempotency_keys
                 (idempotency_key, operation_kind, request_digest, actor_id, trace_id, correlation_id, created_at)
                 VALUES ({}, {}, {}, {}, {}, {}, {}) ON CONFLICT (idempotency_key) DO NOTHING",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.now_sql(),
            ),
            vec![
                backend.uuid_value(context.idempotency_key),
                operation_kind.to_owned().into(),
                request_digest.to_owned().into(),
                backend.uuid_value(context.actor_id),
                context.trace_id.clone().into(),
                backend.uuid_value(context.correlation_id),
            ],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() != 1 {
        return Ok(false);
    }
    // Never create a common key around a detached receipt of either kind.
    // This also covers bootstrap imports, which have no subtype row.
    if has_release_operation_subtype(transaction, context.idempotency_key).await? {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(true)
}

pub(crate) async fn has_release_operation_subtype<C: ConnectionTrait>(
    connection: &C,
    key: Uuid,
) -> Result<bool, ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let param = backend.placeholder(1);
    let row=connection.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),format!(
        "SELECT (EXISTS (SELECT 1 FROM module_static_distribution_admission_operations WHERE idempotency_key={param}) OR EXISTS (SELECT 1 FROM module_static_distribution_revocation_operations WHERE idempotency_key={param})) AS present"
    ),vec![backend.uuid_value(key)])).await.map_err(store_error)?.ok_or_else(||store_error("release receipt subtype lookup returned no row"))?;
    backend.bool_from_row(&row, "present").map_err(store_error)
}

fn stored_release_command_context(
    row: &QueryResult,
    backend: SupportedBackend,
    idempotency_key: Uuid,
) -> Result<ModuleCommandContext, ModuleStaticDistributionReleaseError> {
    Ok(ModuleCommandContext {
        actor_id: uuid_from_row(row, "actor_id", backend).map_err(store_error)?,
        tenant_id: None,
        trace_id: row.try_get("", "trace_id").map_err(store_error)?,
        correlation_id: uuid_from_row(row, "correlation_id", backend).map_err(store_error)?,
        idempotency_key,
    })
}

async fn reserve_admission_operation(
    transaction: &DatabaseTransaction,
    context: &ModuleCommandContext,
    request_digest: &str,
) -> Result<Option<ModuleStaticDistributionAdmissionReceipt>, ModuleStaticDistributionReleaseError>
{
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    if !try_reserve_release_idempotency_key(transaction, "admit", context, request_digest).await? {
        return load_admission_operation(transaction, context, request_digest)
            .await?
            .map(Some)
            .ok_or(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_admission_operations
                 (idempotency_key, request_digest, actor_id, created_at)
                 VALUES ({}, {}, {}, {}) ON CONFLICT (idempotency_key) DO NOTHING",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.now_sql(),
            ),
            vec![
                backend.uuid_value(context.idempotency_key),
                request_digest.to_owned().into(),
                backend.uuid_value(context.actor_id),
            ],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(None)
}

async fn load_admission_operation<C: ConnectionTrait>(
    connection: &C,
    context: &ModuleCommandContext,
    request_digest: &str,
) -> Result<Option<ModuleStaticDistributionAdmissionReceipt>, ModuleStaticDistributionReleaseError>
{
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    load_release_operation(
        connection,
        ReleaseReceiptKind::Admit,
        context,
        request_digest,
    )
    .await?
    .map(|row| replay_admission_receipt(&row, backend))
    .transpose()
}

async fn complete_admission_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    distribution_release_id: Uuid,
    release_revision: u64,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_admission_operations
                 SET distribution_release_id = {}, release_revision = {}, completed_at = {}
                 WHERE idempotency_key = {} AND distribution_release_id IS NULL",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.now_sql(),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(distribution_release_id),
                revision_value(release_revision)?,
                backend.uuid_value(idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(())
}

fn replay_admission_receipt(
    row: &QueryResult,
    backend: SupportedBackend,
) -> Result<ModuleStaticDistributionAdmissionReceipt, ModuleStaticDistributionReleaseError> {
    let distribution_release_id = optional_uuid_from_row(row, "distribution_release_id", backend)?
        .ok_or(ModuleStaticDistributionReleaseError::IdempotencyConflict)?;
    let release_revision = optional_revision_from_row(row, "release_revision")?
        .ok_or(ModuleStaticDistributionReleaseError::IdempotencyConflict)?;
    let completed = backend
        .bool_from_row(row, "completed")
        .map_err(store_error)?;
    if !completed {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(ModuleStaticDistributionAdmissionReceipt {
        distribution_release_id,
        release_revision,
        created: false,
    })
}

async fn revoke_release(
    transaction: &DatabaseTransaction,
    distribution_release_id: Uuid,
    actor_id: Uuid,
    reason: &str,
    policy_revision: &str,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_releases
                 SET status = 'revoked', revoked_by = {}, revoked_at = {},
                     revocation_reason = {}, revocation_policy_revision = {}
                 WHERE distribution_release_id = {} AND status IN ('admitted', 'active', 'superseded')",
                backend.placeholder(1),
                backend.now_sql(),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
            ),
            vec![
                backend.uuid_value(actor_id),
                reason.to_owned().into(),
                policy_revision.to_owned().into(),
                backend.uuid_value(distribution_release_id),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::ReleaseAlreadyRevoked);
    }
    Ok(())
}

async fn reserve_revocation_operation(
    transaction: &DatabaseTransaction,
    context: &ModuleCommandContext,
    request_digest: &str,
) -> Result<Option<ModuleStaticDistributionRevocationReceipt>, ModuleStaticDistributionReleaseError>
{
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    if !try_reserve_release_idempotency_key(transaction, "revoke", context, request_digest).await? {
        return load_revocation_operation(transaction, context, request_digest)
            .await?
            .map(Some)
            .ok_or(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_revocation_operations
                 (idempotency_key, request_digest, actor_id, created_at)
                 VALUES ({}, {}, {}, {}) ON CONFLICT (idempotency_key) DO NOTHING",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.now_sql(),
            ),
            vec![
                backend.uuid_value(context.idempotency_key),
                request_digest.to_owned().into(),
                backend.uuid_value(context.actor_id),
            ],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(None)
}

async fn load_revocation_operation<C: ConnectionTrait>(
    connection: &C,
    context: &ModuleCommandContext,
    request_digest: &str,
) -> Result<Option<ModuleStaticDistributionRevocationReceipt>, ModuleStaticDistributionReleaseError>
{
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let Some(row) = load_release_operation(
        connection,
        ReleaseReceiptKind::Revoke,
        context,
        request_digest,
    )
    .await?
    else {
        return Ok(None);
    };
    let completed = backend
        .bool_from_row(&row, "completed")
        .map_err(store_error)?;
    if !completed {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(Some(ModuleStaticDistributionRevocationReceipt {
        distribution_release_id: optional_uuid_from_row(&row, "distribution_release_id", backend)?
            .ok_or(ModuleStaticDistributionReleaseError::IdempotencyConflict)?,
        release_state_revision: optional_revision_from_row(&row, "release_revision")?
            .ok_or(ModuleStaticDistributionReleaseError::IdempotencyConflict)?,
        was_active: optional_bool_from_row(&row, "was_active", backend)?
            .ok_or(ModuleStaticDistributionReleaseError::IdempotencyConflict)?,
        created: false,
    }))
}

async fn complete_revocation_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    distribution_release_id: Uuid,
    release_state_revision: u64,
    was_active: bool,
) -> Result<(), ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_revocation_operations
                 SET distribution_release_id = {}, release_state_revision = {}, was_active = {},
                     completed_at = {}
                 WHERE idempotency_key = {} AND distribution_release_id IS NULL",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.now_sql(),
                backend.placeholder(4),
            ),
            vec![
                backend.uuid_value(distribution_release_id),
                revision_value(release_state_revision)?,
                was_active.into(),
                backend.uuid_value(idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionReleaseError::IdempotencyConflict);
    }
    Ok(())
}

pub(crate) async fn load_release_record<C: ConnectionTrait>(
    connection: &C,
    distribution_release_id: Uuid,
    lock_row: bool,
) -> Result<ModuleStaticDistributionRelease, ModuleStaticDistributionReleaseError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let lock = if lock_row && backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT release.distribution_release_id, release.distribution_build_id,
                        release.predecessor_release_id, release.release_revision,
                        release.composition_revision, release.composition_digest,
                        release.bundle_reference, release.bundle_root_digest,
                        release.role_set_digest, release.role_artifacts_json,
                        release.sbom_reference, release.sbom_digest,
                        release.provenance_reference, release.provenance_digest,
                        release.signature_reference, release.signature_digest,
                        release.test_evidence_reference, release.test_evidence_digest,
                        release.status, release.admitted_by, release.admitted_at, release.activated_at,
                        release.superseded_at, release.revoked_by, release.revoked_at,
                        release.revocation_reason, release.revocation_policy_revision,
                        admission.verifier_identity, admission.policy_revision,
                        admission.evidence_reference, admission.evidence_digest,
                        admission.signature_verified, admission.provenance_verified,
                        admission.sbom_verified, admission.test_evidence_verified,
                        admission.dependency_policy_verified, admission.verified_at
                 FROM module_static_distribution_releases AS release
                 JOIN module_static_distribution_release_admissions AS admission
                   ON admission.distribution_release_id = release.distribution_release_id
                 WHERE release.distribution_release_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(distribution_release_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionReleaseError::ReleaseNotFound)?;
    let mut release = ModuleStaticDistributionRelease {
        distribution_release_id: uuid_from_row(&row, "distribution_release_id", backend)
            .map_err(store_error)?,
        distribution_build_id: uuid_from_row(&row, "distribution_build_id", backend)
            .map_err(store_error)?,
        predecessor_release_id: optional_uuid_from_row(&row, "predecessor_release_id", backend)?,
        release_revision: revision_from_row(&row, "release_revision", false)?,
        composition_revision: revision_from_row(&row, "composition_revision", false)?,
        composition_digest: row.try_get("", "composition_digest").map_err(store_error)?,
        evidence: ModuleStaticDistributionBuildEvidence {
            bundle_reference: row.try_get("", "bundle_reference").map_err(store_error)?,
            bundle_root_digest: row.try_get("", "bundle_root_digest").map_err(store_error)?,
            role_set_digest: row.try_get("", "role_set_digest").map_err(store_error)?,
            roles: serde_json::from_str(
                &row.try_get::<String>("", "role_artifacts_json")
                    .map_err(store_error)?,
            )
            .map_err(store_error)?,
            sbom_reference: row.try_get("", "sbom_reference").map_err(store_error)?,
            sbom_digest: row.try_get("", "sbom_digest").map_err(store_error)?,
            provenance_reference: row
                .try_get("", "provenance_reference")
                .map_err(store_error)?,
            provenance_digest: row.try_get("", "provenance_digest").map_err(store_error)?,
            signature_reference: row
                .try_get("", "signature_reference")
                .map_err(store_error)?,
            signature_digest: row.try_get("", "signature_digest").map_err(store_error)?,
            test_evidence_reference: row
                .try_get("", "test_evidence_reference")
                .map_err(store_error)?,
            test_evidence_digest: row
                .try_get("", "test_evidence_digest")
                .map_err(store_error)?,
        },
        status: ModuleStaticDistributionReleaseStatus::parse(
            &row.try_get::<String>("", "status").map_err(store_error)?,
        )?,
        admitted_by: uuid_from_row(&row, "admitted_by", backend).map_err(store_error)?,
        admitted_at: datetime_from_row(&row, "admitted_at", backend)?,
        activated_at: optional_datetime_from_row(&row, "activated_at", backend)?,
        superseded_at: optional_datetime_from_row(&row, "superseded_at", backend)?,
        revoked_by: optional_uuid_from_row(&row, "revoked_by", backend)?,
        revoked_at: optional_datetime_from_row(&row, "revoked_at", backend)?,
        revocation_reason: row.try_get("", "revocation_reason").map_err(store_error)?,
        revocation_policy_revision: row
            .try_get("", "revocation_policy_revision")
            .map_err(store_error)?,
        verified_at: datetime_from_row(&row, "verified_at", backend)?,
        admission: ModuleStaticDistributionReleaseAdmission {
            verifier_identity: row.try_get("", "verifier_identity").map_err(store_error)?,
            policy_revision: row.try_get("", "policy_revision").map_err(store_error)?,
            evidence_reference: row.try_get("", "evidence_reference").map_err(store_error)?,
            evidence_digest: row.try_get("", "evidence_digest").map_err(store_error)?,
            signature_verified: row.try_get("", "signature_verified").map_err(store_error)?,
            provenance_verified: row
                .try_get("", "provenance_verified")
                .map_err(store_error)?,
            sbom_verified: row.try_get("", "sbom_verified").map_err(store_error)?,
            test_evidence_verified: row
                .try_get("", "test_evidence_verified")
                .map_err(store_error)?,
            dependency_policy_verified: row
                .try_get("", "dependency_policy_verified")
                .map_err(store_error)?,
        },
        items: Vec::new(),
    };
    validate_admission(&release.admission, &release.admission.policy_revision)?;
    let build = load_build(connection, release.distribution_build_id)
        .await
        .map_err(distribution_error)?;
    ensure_build_ready(&build)?;
    ensure_release_matches_build(&release, &build)?;
    release.items = build.items;
    Ok(release)
}

fn datetime_from_row(
    row: &QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<chrono::DateTime<chrono::Utc>, ModuleStaticDistributionReleaseError> {
    match backend {
        SupportedBackend::Postgres => row.try_get("", column).map_err(store_error),
        SupportedBackend::Sqlite => crate::backend::parse_sqlite_datetime(
            &row.try_get::<String>("", column).map_err(store_error)?,
        )
        .map_err(store_error),
    }
}

fn optional_datetime_from_row(
    row: &QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<Option<chrono::DateTime<chrono::Utc>>, ModuleStaticDistributionReleaseError> {
    match backend {
        SupportedBackend::Postgres => row.try_get("", column).map_err(store_error),
        SupportedBackend::Sqlite => row
            .try_get::<Option<String>>("", column)
            .map_err(store_error)?
            .as_deref()
            .map(crate::backend::parse_sqlite_datetime)
            .transpose()
            .map_err(store_error),
    }
}

fn optional_uuid_from_row(
    row: &QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<Option<Uuid>, ModuleStaticDistributionReleaseError> {
    backend
        .optional_uuid_from_row(row, column)
        .map_err(store_error)
}

fn optional_bool_from_row(
    row: &QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<Option<bool>, ModuleStaticDistributionReleaseError> {
    match backend {
        SupportedBackend::Postgres => row.try_get("", column).map_err(store_error),
        SupportedBackend::Sqlite => row
            .try_get::<Option<i64>>("", column)
            .map_err(store_error)
            .and_then(|value| match value {
                Some(0) => Ok(Some(false)),
                Some(1) => Ok(Some(true)),
                Some(_) => Err(ModuleStaticDistributionReleaseError::Store(
                    "stored boolean is invalid".to_string(),
                )),
                None => Ok(None),
            }),
    }
}

fn revision_value(value: u64) -> Result<sea_orm::Value, ModuleStaticDistributionReleaseError> {
    i64::try_from(value)
        .map(Into::into)
        .map_err(|_| ModuleStaticDistributionReleaseError::RevisionOverflow)
}

fn revision_from_row(
    row: &QueryResult,
    column: &str,
    allow_zero: bool,
) -> Result<u64, ModuleStaticDistributionReleaseError> {
    let value: i64 = row.try_get("", column).map_err(store_error)?;
    u64::try_from(value)
        .ok()
        .filter(|value| allow_zero || *value > 0)
        .ok_or_else(|| {
            ModuleStaticDistributionReleaseError::Store("release revision is invalid".to_string())
        })
}

fn optional_revision_from_row(
    row: &QueryResult,
    column: &str,
) -> Result<Option<u64>, ModuleStaticDistributionReleaseError> {
    let value: Option<i64> = row.try_get("", column).map_err(store_error)?;
    value
        .map(|value| {
            u64::try_from(value)
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| {
                    ModuleStaticDistributionReleaseError::Store(
                        "release revision is invalid".to_string(),
                    )
                })
        })
        .transpose()
}

fn promotion_evidence_error(
    error: ModuleStaticPromotionError,
) -> ModuleStaticDistributionReleaseError {
    match error {
        ModuleStaticPromotionError::Store(message) => {
            ModuleStaticDistributionReleaseError::Store(message)
        }
        _ => ModuleStaticDistributionReleaseError::PromotionEvidenceChanged,
    }
}

fn promotion_error(error: impl std::fmt::Display) -> ModuleStaticDistributionReleaseError {
    ModuleStaticDistributionReleaseError::Store(error.to_string())
}

fn distribution_error(error: impl std::fmt::Display) -> ModuleStaticDistributionReleaseError {
    ModuleStaticDistributionReleaseError::Store(error.to_string())
}

fn store_error(error: impl std::fmt::Display) -> ModuleStaticDistributionReleaseError {
    ModuleStaticDistributionReleaseError::Store(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::distribution_bootstrap::tests::{
        admission, context, digest, evidence, setup_owner_schema,
    };
    use sea_orm::{Database, DbBackend, Statement};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    };

    #[derive(Clone)]
    struct Authority {
        allowed: Arc<AtomicBool>,
        commit_allowed: Arc<AtomicBool>,
    }
    impl Authority {
        fn new() -> Self {
            Self {
                allowed: Arc::new(AtomicBool::new(true)),
                commit_allowed: Arc::new(AtomicBool::new(true)),
            }
        }
        fn check(&self) -> Result<(), ModuleStaticDistributionReleaseError> {
            if self.allowed.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(ModuleStaticDistributionReleaseError::AuthorizationDenied)
            }
        }
        fn check_commit(&self) -> Result<(), ModuleStaticDistributionReleaseError> {
            self.check()?;
            if self.commit_allowed.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(ModuleStaticDistributionReleaseError::AuthorizationDenied)
            }
        }
    }
    #[async_trait]
    impl ModuleStaticDistributionReleaseAuthorizer for Authority {
        async fn authorize_admission(
            &self,
            _: &DatabaseTransaction,
            _: &ModuleStaticDistributionAdmissionCommand,
        ) -> Result<(), ModuleStaticDistributionReleaseError> {
            self.check()
        }
        async fn authorize_revocation(
            &self,
            _: &DatabaseTransaction,
            _: &ModuleStaticDistributionRevocationCommand,
        ) -> Result<(), ModuleStaticDistributionReleaseError> {
            self.check()
        }
        async fn ensure_admission_authority_at_commit(
            &self,
            _: &DatabaseTransaction,
            _: &ModuleStaticDistributionAdmissionCommand,
        ) -> Result<(), ModuleStaticDistributionReleaseError> {
            self.check_commit()
        }
        async fn ensure_revocation_authority_at_commit(
            &self,
            _: &DatabaseTransaction,
            _: &ModuleStaticDistributionRevocationCommand,
        ) -> Result<(), ModuleStaticDistributionReleaseError> {
            self.check_commit()
        }
    }

    #[derive(Clone)]
    struct Verifier {
        authority: Authority,
        mode: Arc<AtomicU8>,
        barrier: Option<Arc<tokio::sync::Barrier>>,
    }
    #[async_trait]
    impl ModuleStaticDistributionReleaseVerifier for Verifier {
        async fn verify(
            &self,
            request: ModuleStaticDistributionReleaseVerificationRequest,
        ) -> Result<
            ModuleStaticDistributionReleaseAdmission,
            ModuleStaticDistributionReleaseVerifyError,
        > {
            assert_eq!(request.policy_revision, admission().policy_revision);
            if let Some(barrier) = &self.barrier {
                barrier.wait().await;
            }
            match self.mode.load(Ordering::SeqCst) {
                1 => self.authority.allowed.store(false, Ordering::SeqCst),
                2 => self.authority.commit_allowed.store(false, Ordering::SeqCst),
                _ => {}
            }
            Ok(admission())
        }
    }

    struct Worker;
    #[async_trait]
    impl crate::ModuleStaticDistributionWorkerAuthorizer for Worker {
        async fn authorize_claim(
            &self,
            _: &crate::ModuleStaticDistributionClaimCommand,
        ) -> Result<(), crate::ModuleStaticDistributionError> {
            Ok(())
        }
        async fn authorize_heartbeat(
            &self,
            _: &crate::ModuleStaticDistributionHeartbeatCommand,
        ) -> Result<(), crate::ModuleStaticDistributionError> {
            Ok(())
        }
        async fn authorize_completion(
            &self,
            _: &ModuleStaticDistributionCompletionCommand,
        ) -> Result<(), crate::ModuleStaticDistributionError> {
            Ok(())
        }
    }

    async fn seed_completed_build(db: &DatabaseConnection) -> Uuid {
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        let build = Uuid::new_v4();
        let source = digest('a');
        let reference = format!("cas://{source}");
        let toolchain = digest('b');
        let target = "x86_64-unknown-linux-gnu";
        let composition_digest = module_static_distribution_composition_digest(
            &reference,
            &source,
            &toolchain,
            target,
            &[],
        )
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("INSERT INTO module_static_distribution_builds (distribution_build_id, composition_revision, composition_digest, platform_source_reference, platform_source_digest, toolchain_digest, build_target, status, requested_by) VALUES ({},1,{},{},{},{},{},'queued',{})",
                backend.placeholder(1),backend.placeholder(2),backend.placeholder(3),backend.placeholder(4),backend.placeholder(5),backend.placeholder(6),backend.placeholder(7)),
            vec![backend.uuid_value(build),composition_digest.clone().into(),reference.into(),source.into(),toolchain.into(),target.to_string().into(),backend.uuid_value(Uuid::new_v4())],
        )).await.unwrap();
        let tx = crate::backend::begin_fenced_transaction(db).await.unwrap();
        crate::distribution::advance_distribution_state(&tx, 0, 1, build)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let worker = crate::ModuleControlPlane::new(db.clone()).static_distribution_worker(Worker);
        let work = worker
            .claim_next(crate::ModuleStaticDistributionClaimCommand {
                runner_id: "worker".into(),
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.build.distribution_build_id, build);
        worker
            .complete(ModuleStaticDistributionCompletionCommand {
                claim_id: work.claim_id,
                runner_id: "worker".into(),
                distribution_build_id: build,
                composition_revision: 1,
                composition_digest,
                outcome: ModuleStaticDistributionCompletionOutcome::Succeeded {
                    evidence: Box::new(evidence()),
                },
            })
            .await
            .unwrap();
        build
    }

    fn release_service(
        db: DatabaseConnection,
        authority: Authority,
        verifier: Verifier,
    ) -> SeaOrmModuleStaticDistributionReleaseService<Authority, Verifier> {
        let infra = ControlPlaneInfrastructure::for_database(db.clone());
        SeaOrmModuleStaticDistributionReleaseService::with_infrastructure(
            db, authority, verifier, infra,
        )
    }

    #[test]
    fn admission_requires_every_independent_verification_fact() {
        let mut admission = ModuleStaticDistributionReleaseAdmission {
            verifier_identity: "distribution-verifier".to_string(),
            policy_revision: "policy-current".to_string(),
            evidence_reference: "evidence://distribution/admission".to_string(),
            evidence_digest: format!("sha256:{}", "a".repeat(64)),
            signature_verified: true,
            provenance_verified: true,
            sbom_verified: true,
            test_evidence_verified: true,
            dependency_policy_verified: true,
        };
        assert!(admission.admitted());
        admission.dependency_policy_verified = false;
        assert!(!admission.admitted());
    }

    #[tokio::test]
    async fn release_admission_and_revocation_recheck_authority_at_commit_including_replay() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup_owner_schema(&db).await;
        let build = seed_completed_build(&db).await;
        let authority = Authority::new();
        let mode = Arc::new(AtomicU8::new(1));
        let service = release_service(
            db.clone(),
            authority.clone(),
            Verifier {
                authority: authority.clone(),
                mode: mode.clone(),
                barrier: None,
            },
        );
        let command = ModuleStaticDistributionAdmissionCommand {
            distribution_build_id: build,
            expected_release_revision: 0,
            verification_policy_revision: admission().policy_revision,
            context: context(),
        };
        // The first successful preflight is not authorization to publish an
        // externally verified result after the actor has lost authority.
        assert!(matches!(
            service.admit(command.clone()).await,
            Err(ModuleStaticDistributionReleaseError::AuthorizationDenied)
        ));
        authority.allowed.store(true, Ordering::SeqCst);
        mode.store(2, Ordering::SeqCst);
        // This denial occurs only after verification on the final commit
        // boundary. Receipt, state, release and event must roll back.
        assert!(matches!(
            service.admit(command.clone()).await,
            Err(ModuleStaticDistributionReleaseError::AuthorizationDenied)
        ));
        assert_eq!(service.current_state().await.unwrap().revision, 0);
        assert!(
            load_admission_operation(
                &db,
                &command.context,
                &crate::idempotency::semantic_request_digest(&command).unwrap()
            )
            .await
            .unwrap()
            .is_none()
        );
        authority.commit_allowed.store(true, Ordering::SeqCst);
        mode.store(0, Ordering::SeqCst);
        let first = service.admit(command.clone()).await.unwrap();
        assert!(first.created);
        let mut replay = command.clone();
        replay.context.trace_id = "test:retry".into();
        replay.context.correlation_id = Uuid::new_v4();
        assert_eq!(
            service.admit(replay).await.unwrap(),
            ModuleStaticDistributionAdmissionReceipt {
                created: false,
                ..first.clone()
            }
        );
        authority.commit_allowed.store(false, Ordering::SeqCst);
        assert!(matches!(
            service.admit(command).await,
            Err(ModuleStaticDistributionReleaseError::AuthorizationDenied)
        ));

        let revoke = ModuleStaticDistributionRevocationCommand {
            distribution_release_id: first.distribution_release_id,
            expected_release_revision: 1,
            policy_revision: "policy-current".into(),
            reason: "test revocation".into(),
            context: context(),
        };
        assert!(matches!(
            service.revoke(revoke.clone()).await,
            Err(ModuleStaticDistributionReleaseError::AuthorizationDenied)
        ));
        assert_eq!(
            service
                .load_release(first.distribution_release_id)
                .await
                .unwrap()
                .status,
            ModuleStaticDistributionReleaseStatus::Admitted
        );
        authority.commit_allowed.store(true, Ordering::SeqCst);
        let revoked = service.revoke(revoke.clone()).await.unwrap();
        assert!(revoked.created);
        assert_eq!(
            service.revoke(revoke.clone()).await.unwrap(),
            ModuleStaticDistributionRevocationReceipt {
                created: false,
                ..revoked
            }
        );
        authority.commit_allowed.store(false, Ordering::SeqCst);
        assert!(matches!(
            service.revoke(revoke).await,
            Err(ModuleStaticDistributionReleaseError::AuthorizationDenied)
        ));
    }

    #[tokio::test]
    async fn release_idempotency_receipt_persists_and_replays_full_platform_context() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup_owner_schema(&db).await;
        let request_digest = digest('a');
        let context = context();
        // A committed orphan common key is corruption, not proof the
        // release operation should be reconstructed on retry.
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        assert!(
            try_reserve_release_idempotency_key(&tx, "admit", &context, &request_digest)
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();
        assert!(matches!(
            load_admission_operation(&db, &context, &request_digest).await,
            Err(ModuleStaticDistributionReleaseError::IdempotencyConflict)
        ));
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        assert!(matches!(
            reserve_admission_operation(&tx, &context, &request_digest).await,
            Err(ModuleStaticDistributionReleaseError::IdempotencyConflict)
        ));
        tx.rollback().await.unwrap();

        // The opposite split must not synthesize a missing common key.
        let orphan_id = Uuid::new_v4();
        let mut orphan = context.clone();
        orphan.idempotency_key = orphan_id;
        db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO module_static_distribution_revocation_operations (idempotency_key,request_digest,actor_id) VALUES (?1,?2,?3)",
            vec![orphan_id.to_string().into(),request_digest.clone().into(),context.actor_id.to_string().into()],
        )).await.unwrap();
        assert!(matches!(
            load_revocation_operation(&db, &orphan, &request_digest).await,
            Err(ModuleStaticDistributionReleaseError::IdempotencyConflict)
        ));
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        assert!(matches!(
            reserve_revocation_operation(&tx, &orphan, &request_digest).await,
            Err(ModuleStaticDistributionReleaseError::IdempotencyConflict)
        ));
        tx.rollback().await.unwrap();
        let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "SELECT operation_kind,actor_id,trace_id,correlation_id FROM module_static_distribution_release_idempotency_keys WHERE idempotency_key=?1",
            vec![context.idempotency_key.to_string().into()])).await.unwrap().unwrap();
        assert_eq!(
            row.try_get::<String>("", "operation_kind").unwrap(),
            "admit"
        );
        assert_eq!(
            row.try_get::<String>("", "actor_id").unwrap(),
            context.actor_id.to_string()
        );
        assert_eq!(
            row.try_get::<String>("", "trace_id").unwrap(),
            context.trace_id
        );
        assert_eq!(
            row.try_get::<String>("", "correlation_id").unwrap(),
            context.correlation_id.to_string()
        );
    }

    #[tokio::test]
    async fn missing_rollout_singleton_does_not_admit_release() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        setup_owner_schema(&db).await;
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        ensure_no_static_transition_in_progress(&tx).await.unwrap();
        tx.execute_unprepared("DELETE FROM module_static_distribution_rollout_state")
            .await
            .unwrap();
        assert!(matches!(
            ensure_no_static_transition_in_progress(&tx).await,
            Err(ModuleStaticDistributionReleaseError::Store(_))
        ));
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_concurrent_release_admission_replays_exact_common_and_operation_receipt() {
        use sea_orm::ConnectOptions;
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
        async fn connection(url: &str) -> DatabaseConnection {
            let mut opts = ConnectOptions::new(url);
            opts.max_connections(1)
                .min_connections(1)
                .sqlx_logging(false);
            Database::connect(opts).await.unwrap()
        }
        let admin = connection(&url).await;
        let a = connection(&url).await;
        let b = connection(&url).await;
        let schema = format!("release_receipt_{}", Uuid::new_v4().simple());
        admin
            .execute_unprepared(&format!(
                "CREATE SCHEMA {schema}; SET search_path TO {schema}"
            ))
            .await
            .unwrap();
        for replica in [&a, &b] {
            replica
                .execute_unprepared(&format!("SET search_path TO {schema}"))
                .await
                .unwrap();
        }
        setup_owner_schema(&admin).await;
        let build = seed_completed_build(&admin).await;
        let authority = Authority::new();
        let verifier = Verifier {
            authority: authority.clone(),
            mode: Arc::new(AtomicU8::new(0)),
            barrier: Some(Arc::new(tokio::sync::Barrier::new(2))),
        };
        let left = release_service(a, authority.clone(), verifier.clone());
        let right = release_service(b, authority, verifier);
        let cmd = ModuleStaticDistributionAdmissionCommand {
            distribution_build_id: build,
            expected_release_revision: 0,
            verification_policy_revision: admission().policy_revision,
            context: context(),
        };
        let (one, two) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(left.admit(cmd.clone()), right.admit(cmd.clone()))
        })
        .await
        .expect("both preflights must reach verifier without holding owner locks");
        let one = one.unwrap();
        let two = two.unwrap();
        assert_ne!(one.created, two.created);
        assert_eq!(one.distribution_release_id, two.distribution_release_id);
        assert_eq!(one.release_revision, two.release_revision);
        assert_eq!(load_release_state(&admin, false).await.unwrap().revision, 1);
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
