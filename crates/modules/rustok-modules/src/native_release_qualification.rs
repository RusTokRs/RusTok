//! Owner-side native release qualification. Only references cross the
//! caller boundary. The owner reads the immutable publication receipt and
//! reviewed candidate itself, verifies signed evidence, and selects the
//! current deployment and dependency policy independently. This is not an
//! installable release receipt; the separate bundle admission requalifies.
use async_trait::async_trait;
use rustok_build::BuildExecutionPlan;
use rustok_build_source::CasArchiveStore;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

mod admission;
mod installation;
mod publication;
pub use admission::{
    MAX_NATIVE_RELEASE_BUNDLE_BYTES, NATIVE_RELEASE_BUNDLE_MEDIA_TYPE,
    NativeReleaseAdmissionAuthorizer, NativeReleaseAdmissionCommand, NativeReleaseAdmissionReceipt,
    NativeReleaseBundlePayload, NativeReleaseBundleReference, NativeReleaseBundleVerifier,
};
pub use installation::{
    NativeReleaseExecutableReader, NativeReleaseInstallBinding, NativeReleaseInstallGrant,
    NativeReleaseInstallRegistry, NativeReleaseInstallRequest, NativeReleaseInstallSelection,
    NativeReleaseInstallService, NativeReleasePreparedTarget,
};
pub use publication::{NativeReleaseBundlePublication, NativeReleaseBundlePublicationAuthorizer};

use crate::{
    ModuleCommandContext, ModuleStaticDistributionRole, NativeCandidateLease,
    NativeCandidateLeaseError, NativeCandidateSource, NativeReleaseRoleSelection,
    NativeReleaseTestEvidence, NativeReleaseTestEvidenceReference,
    NativeServerBuildEvidenceReference, NativeServerPublicationAuthority,
    NativeServerPublicationError, NativeServerPublicationReceipt,
    backend::{SupportedBackend, begin_fenced_transaction, set_platform_scope},
    native_candidate_admission::{read_bound_source, verify_source_overlay},
    native_candidate_lease::{current_lease, ensure_lease_live},
    native_candidate_publication::{check_inventory, validate_command},
    native_server_observed_build_inputs_digest,
    trust::{is_sha256_digest, sha256_digest},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseQualificationCommand {
    pub attempt_id: Uuid,
    pub context: ModuleCommandContext,
    pub build_id: Uuid,
    pub publication_id: Uuid,
    pub build_evidence: NativeServerBuildEvidenceReference,
    pub test_evidence: NativeReleaseTestEvidenceReference,
}

/// This value comes only from an independent host-owned review and current
/// authorization fence, not from the command or a result uploaded by a worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseQualificationAuthority {
    pub publication: NativeServerPublicationAuthority,
    pub policy_revision: String,
    pub reviewer_identity: String,
    pub required_roles: Vec<ModuleStaticDistributionRole>,
    /// Exact reviewed build input set, including registry checksums and
    /// observed features. Never auto-approved from the presented SBOM.
    pub expected_build_inputs_digest: String,
}

#[async_trait]
pub trait NativeReleaseQualificationAuthorizer: Send + Sync {
    /// Check the platform actor, reviewed candidate, independently selected
    /// topology and dependency policy on this transaction before source locks.
    /// Hold the authorization through commit, including a replay.
    async fn authorize_qualification(
        &self,
        transaction: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError>;
}

/// Raw bytes returned only after the configured verifier has independently
/// checked the exact server + two evidence subjects under current trust.
pub struct NativeReleaseEvidenceDocuments {
    pub build: Vec<u8>,
    pub tests: Vec<u8>,
}

#[async_trait]
pub trait NativeReleaseEvidenceVerifier: Send + Sync {
    async fn verify_evidence(
        &self,
        receipt: &NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        plan: &BuildExecutionPlan,
        build: &NativeServerBuildEvidenceReference,
        tests: &NativeReleaseTestEvidenceReference,
    ) -> Result<NativeReleaseEvidenceDocuments, NativeServerPublicationError>;
}

#[async_trait]
impl<V: NativeReleaseEvidenceVerifier + ?Sized> NativeReleaseEvidenceVerifier
    for std::sync::Arc<V>
{
    async fn verify_evidence(
        &self,
        receipt: &NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        plan: &BuildExecutionPlan,
        build: &NativeServerBuildEvidenceReference,
        tests: &NativeReleaseTestEvidenceReference,
    ) -> Result<NativeReleaseEvidenceDocuments, NativeServerPublicationError> {
        (**self)
            .verify_evidence(receipt, authority, plan, build, tests)
            .await
    }
}

/// Sealed, ephemeral owner result. No serde deserializer or public constructor;
/// a worker cannot produce this result by posting a JSON verdict. It binds
/// the current authorization, exact publication and role/dependency selection.
/// It must not be used as authority to install or activate anything.
pub struct NativeReleaseQualification {
    command: NativeReleaseQualificationCommand,
    authority: NativeReleaseQualificationAuthority,
    publication: NativeServerPublicationReceipt,
    plan: BuildExecutionPlan,
    selected_roles: NativeReleaseRoleSelection,
    build_inputs_digest: String,
    evidence_digest: String,
}

impl NativeReleaseQualification {
    pub fn command(&self) -> &NativeReleaseQualificationCommand {
        &self.command
    }
    pub fn authority(&self) -> &NativeReleaseQualificationAuthority {
        &self.authority
    }
    pub fn publication(&self) -> &NativeServerPublicationReceipt {
        &self.publication
    }
    pub fn selected_roles(&self) -> &NativeReleaseRoleSelection {
        &self.selected_roles
    }
    pub fn build_inputs_digest(&self) -> &str {
        &self.build_inputs_digest
    }
    pub fn evidence_digest(&self) -> &str {
        &self.evidence_digest
    }
}

pub struct NativeReleaseQualificationService<A, V> {
    db: DatabaseConnection,
    authorizer: A,
    verifier: V,
    source_cas: CasArchiveStore,
}

struct FencedQualification {
    tx: DatabaseTransaction,
    authority: NativeReleaseQualificationAuthority,
    source: NativeCandidateSource,
    lease: NativeCandidateLease,
    receipt: NativeServerPublicationReceipt,
}

impl<A: NativeReleaseQualificationAuthorizer, V: NativeReleaseEvidenceVerifier>
    NativeReleaseQualificationService<A, V>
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

    pub async fn qualify(
        &self,
        command: NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualification, NativeServerPublicationError> {
        if command.context.validate().is_err()
            || command.context.tenant_id.is_some()
            || command.attempt_id.is_nil()
            || command.build_id.is_nil()
            || command.publication_id.is_nil()
        {
            return Err(NativeServerPublicationError::InvalidCommand);
        }
        let FencedQualification {
            tx,
            authority,
            source,
            receipt,
            ..
        } = self.fenced_input(&command, false).await?;
        tx.commit().await?;
        verify_source_overlay(&self.source_cas, &source).await?;
        let plan = source.release_input().execution_plan();
        let documents = self
            .verifier
            .verify_evidence(
                &receipt,
                &authority.publication,
                plan,
                &command.build_evidence,
                &command.test_evidence,
            )
            .await?;
        let (selected_roles, inputs) =
            qualify_documents(&command, &authority, &receipt, plan, &documents)?;

        // External I/O never holds DB locks. Reacquire current authority and
        // serving/input/lease fences in the same order before returning proof.
        let settled = self.fenced_input(&command, true).await?;
        if settled.authority != authority
            || settled.receipt != receipt
            || settled.source.admission() != source.admission()
            || settled.source.release_input().execution_plan() != plan
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let evidence_digest = qualification_digest(
            &command,
            &authority,
            &receipt,
            &selected_roles,
            &inputs,
            &documents,
        )?;
        let final_authority = self
            .authorizer
            .authorize_qualification(&settled.tx, &command)
            .await?;
        if final_authority != authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let backend = SupportedBackend::new(settled.tx.get_database_backend())
            .map_err(sea_orm::DbErr::from)?;
        ensure_lease_live(&settled.tx, backend, &settled.lease).await?;
        settled.tx.commit().await?;
        Ok(NativeReleaseQualification {
            command,
            authority,
            publication: receipt,
            plan: plan.clone(),
            selected_roles,
            build_inputs_digest: inputs,
            evidence_digest,
        })
    }

    async fn fenced_input(
        &self,
        command: &NativeReleaseQualificationCommand,
        reserve: bool,
    ) -> Result<FencedQualification, NativeServerPublicationError> {
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        let authority = self
            .authorizer
            .authorize_qualification(&tx, command)
            .await?;
        fenced_input_with_authority(tx, command, reserve, authority).await
    }
}

async fn fenced_input_with_authority(
    tx: DatabaseTransaction,
    command: &NativeReleaseQualificationCommand,
    reserve: bool,
    authority: NativeReleaseQualificationAuthority,
) -> Result<FencedQualification, NativeServerPublicationError> {
    validate_authority(&authority)?;
    let source = read_bound_source(&tx, command.build_id, reserve).await?;
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let receipt = read_publication(&tx, backend, command).await?;
    if receipt.authority != authority.publication {
        return Err(NativeServerPublicationError::Unauthorized);
    }
    command.test_evidence.validate_for(
        &receipt.command.artifact,
        &receipt.command.signature,
        &command.build_evidence,
    )?;
    let lease = current_lease(&tx, backend, command.build_id)
        .await?
        .filter(|lease| {
            lease.lease_id == receipt.command.lease_id
                && lease.request_id == receipt.command.lease_request.request_id
                && lease.worker_id == authority.publication.worker_id
        })
        .ok_or(NativeCandidateLeaseError::Expired)?;
    ensure_lease_live(&tx, backend, &lease).await?;
    check_inventory(&authority.publication, &source, &lease, &receipt.inventory)?;
    crate::native_server_build_cargo_args(
        source.release_input().execution_plan(),
        &authority.publication.target,
    )?;
    Ok(FencedQualification {
        tx,
        authority,
        source,
        lease,
        receipt,
    })
}

fn validate_authority(
    authority: &NativeReleaseQualificationAuthority,
) -> Result<(), NativeServerPublicationError> {
    let valid = |text: &str, max: usize| {
        !text.trim().is_empty() && text.len() <= max && !text.chars().any(char::is_control)
    };
    if !valid(&authority.policy_revision, 128)
        || !valid(&authority.reviewer_identity, 256)
        || !is_sha256_digest(&authority.expected_build_inputs_digest)
        || authority.required_roles.is_empty()
        || authority.required_roles.len() > 6
    {
        return Err(NativeServerPublicationError::Unauthorized);
    }
    Ok(())
}

async fn read_publication(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    command: &NativeReleaseQualificationCommand,
) -> Result<NativeServerPublicationReceipt, NativeServerPublicationError> {
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT publication_id, lease_id, receipt_json FROM module_native_server_publications WHERE build_id = {}", backend.placeholder(1)),
        [command.build_id.to_string().into()],
    )).await?.ok_or(NativeServerPublicationError::VerificationRejected)?;
    let publication_id: String = row.try_get("", "publication_id")?;
    let lease_id: String = row.try_get("", "lease_id")?;
    let json: String = row.try_get("", "receipt_json")?;
    let receipt: NativeServerPublicationReceipt = serde_json::from_str(&json)
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
    validate_command(&receipt.command)?;
    receipt
        .inventory
        .validate()
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
    if receipt.command.publication_id != command.publication_id
        || publication_id != command.publication_id.to_string()
        || receipt.command.lease_request.build_id != command.build_id
        || lease_id != receipt.command.lease_id.to_string()
    {
        return Err(NativeServerPublicationError::VerificationRejected);
    }
    Ok(receipt)
}

fn qualify_documents(
    command: &NativeReleaseQualificationCommand,
    authority: &NativeReleaseQualificationAuthority,
    receipt: &NativeServerPublicationReceipt,
    plan: &BuildExecutionPlan,
    documents: &NativeReleaseEvidenceDocuments,
) -> Result<(NativeReleaseRoleSelection, String), NativeServerPublicationError> {
    let inputs = native_server_observed_build_inputs_digest(receipt, plan, &documents.build)?;
    if inputs != authority.expected_build_inputs_digest {
        return Err(NativeServerPublicationError::VerificationRejected);
    }
    let tests = NativeReleaseTestEvidence::verify_for(
        &documents.tests,
        receipt,
        &command.build_evidence,
        plan,
    )?;
    let selected = tests.select_covered_roles(plan, &authority.required_roles)?;
    Ok((selected, inputs))
}

fn qualification_digest(
    command: &NativeReleaseQualificationCommand,
    authority: &NativeReleaseQualificationAuthority,
    receipt: &NativeServerPublicationReceipt,
    selected_roles: &NativeReleaseRoleSelection,
    inputs: &str,
    documents: &NativeReleaseEvidenceDocuments,
) -> Result<String, NativeServerPublicationError> {
    Ok(sha256_digest(
        &serde_json::to_vec(&(
            command,
            authority,
            receipt,
            selected_roles,
            inputs,
            sha256_digest(&documents.build),
            sha256_digest(&documents.tests),
        ))
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?,
    ))
}

#[cfg(test)]
mod tests;
