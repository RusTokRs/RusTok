//! Durable verified native-server publication boundary. This receipt is not a
//! complete release, rollout, installation or active composition mutation.
use async_trait::async_trait;
use rustok_build_source::CasArchiveStore;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    NativeCandidateBuildAdmissionError, NativeCandidateLease, NativeCandidateLeaseError,
    NativeCandidateLeaseRequest, NativeCandidateSource, NativeServerFile, NativeServerInventory,
    OciArtifactReference,
    backend::{SupportedBackend, begin_fenced_transaction, set_platform_scope},
    native_candidate_admission::{read_bound_source, verify_source_overlay},
    native_candidate_lease::{current_lease, ensure_lease_live},
    trust::is_sha256_digest,
    verify_native_server_inventory,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerPublicationCommand {
    pub attempt_id: Uuid,
    pub publication_id: Uuid,
    pub lease_request: NativeCandidateLeaseRequest,
    pub lease_id: Uuid,
    pub artifact: OciArtifactReference,
    pub signature: OciArtifactReference,
    pub policy_revision: String,
}

/// Exact worker signing intent, before any registry credential or OCI/KMS
/// action. Inventory is derived from the actual bounded build outputs; the
/// owner binds it to its reviewed source, lease, publisher and policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerPublicationIntent {
    pub attempt_id: Uuid,
    pub publication_id: Uuid,
    pub lease_request: NativeCandidateLeaseRequest,
    pub lease_id: Uuid,
    pub policy_revision: String,
    pub registry: String,
    pub repository: String,
    pub inventory: NativeServerInventory,
}

impl NativeServerPublicationIntent {
    pub fn validate(&self) -> Result<(), NativeServerPublicationError> {
        if self.attempt_id.is_nil()
            || self.publication_id.is_nil()
            || self.lease_request.build_id.is_nil()
            || self.lease_request.request_id.is_nil()
            || self.lease_id.is_nil()
            || !valid_text(&self.policy_revision, 128)
            || OciArtifactReference::validate_canonical_repository(&self.registry, &self.repository)
                .is_err()
            || self.inventory.validate().is_err()
            || self.inventory.identity.binding.build_id != self.lease_request.build_id
            || self.inventory.identity.lease_id != self.lease_id
        {
            return Err(NativeServerPublicationError::InvalidCommand);
        }
        Ok(())
    }

    pub fn digest(&self) -> Result<String, NativeServerPublicationError> {
        self.validate()?;
        let bytes =
            serde_json::to_vec(self).map_err(|_| NativeServerPublicationError::InvalidCommand)?;
        Ok(crate::trust::sha256_digest(&bytes))
    }

    fn matches_command(&self, command: &NativeServerPublicationCommand) -> bool {
        self.attempt_id == command.attempt_id
            && self.publication_id == command.publication_id
            && self.lease_request == command.lease_request
            && self.lease_id == command.lease_id
            && self.policy_revision == command.policy_revision
            && self.registry == command.artifact.registry
            && self.repository == command.artifact.repository
            && self.registry == command.signature.registry
            && self.repository == command.signature.repository
    }
}

/// A freshness acknowledgement, not a transferable signing credential.
/// Recheck the immutable intent before each externally visible operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerPublicationConfirmation {
    pub attempt_id: Uuid,
    pub intent_digest: String,
}
impl NativeServerPublicationConfirmation {
    pub fn validate_for(
        &self,
        intent: &NativeServerPublicationIntent,
    ) -> Result<(), NativeServerPublicationError> {
        if self.attempt_id != intent.attempt_id || self.intent_digest != intent.digest()? {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        Ok(())
    }
}

/// Independent host-owned selection, not a policy supplied by the worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerPublicationAuthority {
    pub worker_id: Uuid,
    pub policy_revision: String,
    pub target: String,
    pub source_lock_digest: String,
    pub toolchain_digest: String,
    pub publisher_config_digest: String,
    pub registry: String,
    pub repository: String,
    pub signer_identity: String,
    pub include_iggy: bool,
}

#[async_trait]
pub trait NativeServerPublicationAuthorizer: Send + Sync {
    /// Check the exact prepublication intent under the independent server
    /// publication grant. A live lease alone cannot authorize signing.
    async fn authorize_publication_intent(
        &self,
        transaction: &DatabaseTransaction,
        intent: &NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError>;

    /// Authenticate the worker and select the reviewed deployment policy
    /// while retaining authority through the supplied transaction's commit.
    async fn authorize_publication(
        &self,
        transaction: &DatabaseTransaction,
        command: &NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError>;
}

/// Output only of the independently configured signature verifier. The
/// owner still verifies raw OCI metadata, exact identity and current lease.
/// No worker command field can substitute for the signature decision.
pub struct NativeServerPublicationVerification {
    pub artifact: OciArtifactReference,
    pub signature: OciArtifactReference,
    pub policy_revision: String,
    pub signer_identity: String,
    pub signature_verified: bool,
    pub manifest_bytes: Vec<u8>,
    pub config_bytes: Vec<u8>,
    /// Exact ordered descriptors whose full bytes were independently read
    /// and hashed. An inventory declaration alone is not a verified file.
    pub verified_files: Vec<NativeServerFile>,
}

#[async_trait]
pub trait NativeServerPublicationVerifier: Send + Sync {
    /// Read the exact digest-pinned signature, manifest and config and verify
    /// the signature against independently selected trust material. Read and
    /// hash the full ordered executable layers, not merely their descriptors.
    async fn verify(
        &self,
        command: &NativeServerPublicationCommand,
        authority: &NativeServerPublicationAuthority,
    ) -> Result<NativeServerPublicationVerification, NativeServerPublicationError>;
}

#[async_trait]
impl<V: NativeServerPublicationVerifier + ?Sized> NativeServerPublicationVerifier
    for std::sync::Arc<V>
{
    async fn verify(
        &self,
        command: &NativeServerPublicationCommand,
        authority: &NativeServerPublicationAuthority,
    ) -> Result<NativeServerPublicationVerification, NativeServerPublicationError> {
        (**self).verify(command, authority).await
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerPublicationReceipt {
    pub command: NativeServerPublicationCommand,
    pub authority: NativeServerPublicationAuthority,
    pub inventory: NativeServerInventory,
}

#[derive(Debug, Error)]
pub enum NativeServerPublicationError {
    #[error("native server publication command or policy is invalid")]
    InvalidCommand,
    #[error("native server publication authority is unavailable or changed")]
    Unauthorized,
    #[error("native server signature or signed inventory did not match the reviewed candidate")]
    VerificationRejected,
    #[error("native release executable materialization failed")]
    Materialization,
    #[error("native server signature verification unavailable")]
    VerificationUnavailable,
    #[error("native server signing intent is missing, different or already settled")]
    IntentConflict,
    #[error("different verified server publication already recorded for the candidate")]
    Conflict,
    #[error("different verified native release admission already recorded for the candidate")]
    ReleaseConflict,
    #[error("native server publication store: {0}")]
    Store(#[from] sea_orm::DbErr),
    #[error(transparent)]
    Lease(#[from] NativeCandidateLeaseError),
    #[error(transparent)]
    Source(#[from] NativeCandidateBuildAdmissionError),
}

mod intent;
use intent::ReservedServerPublication;

pub struct NativeServerPublicationService<A, V> {
    db: DatabaseConnection,
    authorizer: A,
    verifier: V,
    source_cas: CasArchiveStore,
}

impl<A: NativeServerPublicationAuthorizer, V: NativeServerPublicationVerifier>
    NativeServerPublicationService<A, V>
{
    pub(crate) fn new(
        db: DatabaseConnection,
        authorizer: A,
        verifier: V,
        source_cas: CasArchiveStore,
    ) -> Self {
        Self {
            db,
            authorizer,
            verifier,
            source_cas,
        }
    }

    /// External verification runs outside DB locks. At settlement recheck
    /// authority, immutable source, live lease and serving base in that order.
    /// Exact replay performs the same verification, never a new release.
    pub async fn record_verified(
        &self,
        command: NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationReceipt, NativeServerPublicationError> {
        validate_command(&command)?;
        let (tx, authority, source, lease, reserved) = self.fenced_input(&command, false).await?;
        tx.commit().await?;
        verify_source_overlay(&self.source_cas, &source).await?;
        let verified = self.verifier.verify(&command, &authority).await?;
        if !verified.signature_verified
            || verified.artifact != command.artifact
            || verified.signature != command.signature
            || verified.policy_revision != authority.policy_revision
            || verified.signer_identity != authority.signer_identity
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let inventory = verify_native_server_inventory(
            &command.artifact,
            &verified.manifest_bytes,
            &verified.config_bytes,
        )
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        if verified.verified_files != inventory.files {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        check_inventory(&authority, &source, &lease, &inventory)?;
        if inventory != reserved.intent.inventory {
            return Err(NativeServerPublicationError::VerificationRejected);
        }

        let (tx, current_authority, current_source, current_lease, current_reserved) =
            self.fenced_input(&command, true).await?;
        if current_authority != authority
            || current_source.admission() != source.admission()
            || current_reserved != reserved
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        check_inventory(
            &current_authority,
            &current_source,
            &current_lease,
            &inventory,
        )?;
        let backend =
            SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
        let receipt = NativeServerPublicationReceipt {
            command,
            authority,
            inventory,
        };
        store_exact(&tx, backend, &receipt).await?;
        // A policy/lease may have expired during DML. Keep both fences
        // through the transaction that settles even an exact replay.
        let final_authority = self
            .authorizer
            .authorize_publication(&tx, &receipt.command)
            .await?;
        if final_authority != receipt.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        ensure_lease_live(&tx, backend, &current_lease).await?;
        tx.commit().await?;
        Ok(receipt)
    }

    async fn fenced_input(
        &self,
        command: &NativeServerPublicationCommand,
        reserve: bool,
    ) -> Result<
        (
            DatabaseTransaction,
            NativeServerPublicationAuthority,
            NativeCandidateSource,
            NativeCandidateLease,
            ReservedServerPublication,
        ),
        NativeServerPublicationError,
    > {
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        let authority = self.authorizer.authorize_publication(&tx, command).await?;
        let (source, lease) =
            fenced_source(&tx, &authority, PublicationFence::from(command), reserve).await?;
        let reserved = intent::read_reservation(&tx, command.lease_request.build_id)
            .await?
            .ok_or(NativeServerPublicationError::IntentConflict)?;
        if !reserved.intent.matches_command(command) || reserved.authority != authority {
            return Err(NativeServerPublicationError::IntentConflict);
        }
        check_inventory(&authority, &source, &lease, &reserved.intent.inventory)?;
        Ok((tx, authority, source, lease, reserved))
    }
}

/// Shared exact assignment coordinates, never an authorization verdict.
struct PublicationFence<'a> {
    request: &'a NativeCandidateLeaseRequest,
    lease_id: Uuid,
    policy_revision: &'a str,
    registry: &'a str,
    repository: &'a str,
}
impl<'a> From<&'a NativeServerPublicationCommand> for PublicationFence<'a> {
    fn from(command: &'a NativeServerPublicationCommand) -> Self {
        Self {
            request: &command.lease_request,
            lease_id: command.lease_id,
            policy_revision: &command.policy_revision,
            registry: &command.artifact.registry,
            repository: &command.artifact.repository,
        }
    }
}
impl<'a> From<&'a NativeServerPublicationIntent> for PublicationFence<'a> {
    fn from(intent: &'a NativeServerPublicationIntent) -> Self {
        Self {
            request: &intent.lease_request,
            lease_id: intent.lease_id,
            policy_revision: &intent.policy_revision,
            registry: &intent.registry,
            repository: &intent.repository,
        }
    }
}

/// Same lock order and current source/lease policy for initial intent,
/// per-stage rechecks and final independently verified receipt.
async fn fenced_source(
    tx: &DatabaseTransaction,
    authority: &NativeServerPublicationAuthority,
    fence: PublicationFence<'_>,
    reserve: bool,
) -> Result<(NativeCandidateSource, NativeCandidateLease), NativeServerPublicationError> {
    let PublicationFence {
        request,
        lease_id,
        policy_revision,
        registry,
        repository,
    } = fence;
    if authority.worker_id.is_nil()
        || authority.policy_revision != policy_revision
        || authority.registry != registry
        || authority.repository != repository
        || !valid_text(&authority.signer_identity, 256)
        || ![
            &authority.source_lock_digest,
            &authority.toolchain_digest,
            &authority.publisher_config_digest,
        ]
        .iter()
        .all(|v| is_sha256_digest(v))
    {
        return Err(NativeServerPublicationError::Unauthorized);
    }
    let source = read_bound_source(tx, request.build_id, reserve).await?;
    let plan = source.release_input().execution_plan();
    crate::native_server_build_cargo_args(plan, &authority.target)
        .map_err(|_| NativeServerPublicationError::Unauthorized)?;
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let lease = current_lease(tx, backend, request.build_id)
        .await?
        .filter(|l| {
            l.lease_id == lease_id
                && l.request_id == request.request_id
                && l.worker_id == authority.worker_id
        })
        .ok_or(NativeCandidateLeaseError::Expired)?;
    ensure_lease_live(tx, backend, &lease).await?;
    Ok((source, lease))
}

fn valid_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

pub(crate) fn validate_command(
    command: &NativeServerPublicationCommand,
) -> Result<(), NativeServerPublicationError> {
    if command.attempt_id.is_nil()
        || command.publication_id.is_nil()
        || command.lease_request.build_id.is_nil()
        || command.lease_request.request_id.is_nil()
        || command.lease_id.is_nil()
        || !valid_text(&command.policy_revision, 128)
        || command.artifact.validate().is_err()
        || command.signature.validate().is_err()
        || command.signature.registry != command.artifact.registry
        || command.signature.repository != command.artifact.repository
        || command.signature.digest == command.artifact.digest
    {
        return Err(NativeServerPublicationError::InvalidCommand);
    }
    Ok(())
}

pub(crate) fn check_inventory(
    authority: &NativeServerPublicationAuthority,
    source: &NativeCandidateSource,
    lease: &NativeCandidateLease,
    inventory: &NativeServerInventory,
) -> Result<(), NativeServerPublicationError> {
    let identity = &inventory.identity;
    let embed_admin = source
        .release_input()
        .execution_plan()
        .cargo_features
        .iter()
        .any(|f| f == "embed-admin");
    if identity.binding != source.admission().binding
        || identity.overlay_digest != source.admission().overlay_digest
        || identity.lease_id != lease.lease_id
        || identity.worker_id != lease.worker_id
        || identity.target != authority.target
        || identity.source_lock_digest != authority.source_lock_digest
        || identity.toolchain_digest != authority.toolchain_digest
        || identity.publisher_config_digest != authority.publisher_config_digest
        || identity.admin_assets_digest.is_some() != embed_admin
        || (inventory.files.len() == 2) != authority.include_iggy
    {
        return Err(NativeServerPublicationError::VerificationRejected);
    }
    Ok(())
}

async fn store_exact(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &NativeServerPublicationReceipt,
) -> Result<(), NativeServerPublicationError> {
    let command = &receipt.command;
    let json =
        serde_json::to_string(receipt).map_err(|_| NativeServerPublicationError::InvalidCommand)?;
    let ids = [
        command.lease_request.build_id.to_string(),
        command.lease_id.to_string(),
        command.publication_id.to_string(),
    ];
    let placeholders = (1..=4).map(|n| backend.placeholder(n)).collect::<Vec<_>>();
    let query = format!(
        "SELECT receipt_json FROM module_native_server_publications WHERE build_id = {} OR lease_id = {} OR publication_id = {}",
        placeholders[0], placeholders[1], placeholders[2]
    );
    let read = || {
        Statement::from_sql_and_values(
            backend.db_backend(),
            &query,
            ids.iter().map(|id| id.clone().into()),
        )
    };
    let existing = tx.query_all_raw(read()).await?;
    if existing.is_empty() {
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO module_native_server_publications (build_id, lease_id, publication_id, receipt_json) VALUES ({}) ON CONFLICT DO NOTHING", placeholders.join(", ")),
            ids.iter().cloned().chain([json.clone()]).map(Into::into),
        )).await?;
    }
    let rows = tx.query_all_raw(read()).await?;
    let [row] = rows.as_slice() else {
        return Err(NativeServerPublicationError::Conflict);
    };
    let stored: String = row.try_get("", "receipt_json")?;
    if stored != json {
        return Err(NativeServerPublicationError::Conflict);
    }
    Ok(())
}
