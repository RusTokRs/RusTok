//! Separate signed complete bundle owner admission. This creates immutable
//! deployment-candidate evidence, not an installation or serving mutation.
use super::*;
use crate::OciArtifactReference;

pub const NATIVE_RELEASE_BUNDLE_MEDIA_TYPE: &str =
    "application/vnd.rustok.native-server.release-bundle+json";
pub const MAX_NATIVE_RELEASE_BUNDLE_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseBundleReference {
    pub artifact: OciArtifactReference,
    pub signature: OciArtifactReference,
}

impl NativeReleaseBundleReference {
    pub fn validate_for(
        &self,
        receipt: &NativeServerPublicationReceipt,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<(), NativeServerPublicationError> {
        self.validate_evidence_for(receipt, &command.build_evidence, &command.test_evidence)
    }

    /// Check exact references without requiring the platform audit context.
    /// External workers have only the host-assigned release request.
    pub fn validate_evidence_for(
        &self,
        receipt: &NativeServerPublicationReceipt,
        build_evidence: &crate::NativeServerBuildEvidenceReference,
        test_evidence: &crate::NativeReleaseTestEvidenceReference,
    ) -> Result<(), NativeServerPublicationError> {
        test_evidence.validate_for(
            &receipt.command.artifact,
            &receipt.command.signature,
            build_evidence,
        )?;
        NativeServerBuildEvidenceReference {
            artifact: self.artifact.clone(),
            signature: self.signature.clone(),
        }
        .validate_for(&receipt.command.artifact, &receipt.command.signature)?;
        if [&self.artifact, &self.signature].iter().any(|reference| {
            [
                &build_evidence.artifact,
                &build_evidence.signature,
                &test_evidence.artifact,
                &test_evidence.signature,
            ]
            .iter()
            .any(|previous| previous.digest == reference.digest)
        }) {
            return Err(NativeServerPublicationError::InvalidCommand);
        }
        Ok(())
    }
}

/// Exact canonical manifest for the selected complete role set and the
/// owner-verified server and evidence. The executable layers remain pinned
/// to the existing native server OCI artifact, never duplicated or retagged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseBundlePayload {
    contract: String,
    pub attempt_id: Uuid,
    pub publication: NativeServerPublicationReceipt,
    pub build_evidence: NativeServerBuildEvidenceReference,
    pub test_evidence: NativeReleaseTestEvidenceReference,
    pub selected_roles: NativeReleaseRoleSelection,
    pub release_policy_revision: String,
    pub reviewer_identity: String,
    pub build_inputs_digest: String,
    pub qualification_digest: String,
}

impl NativeReleaseBundlePayload {
    pub fn encode(&self) -> Result<Vec<u8>, NativeServerPublicationError> {
        let bytes = serde_json::to_vec(self)
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        if bytes.len() as u64 > MAX_NATIVE_RELEASE_BUNDLE_BYTES {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        Ok(bytes)
    }
}

impl NativeReleaseQualification {
    /// Only the sealed owner qualification creates the expected payload. The
    /// publisher signs these exact bytes as a distinct server referrer.
    pub fn bundle_payload(&self) -> NativeReleaseBundlePayload {
        NativeReleaseBundlePayload {
            contract: "rustok.native-server.release-bundle".into(),
            attempt_id: self.command.attempt_id,
            publication: self.publication.clone(),
            build_evidence: self.command.build_evidence.clone(),
            test_evidence: self.command.test_evidence.clone(),
            selected_roles: self.selected_roles.clone(),
            release_policy_revision: self.authority.policy_revision.clone(),
            reviewer_identity: self.authority.reviewer_identity.clone(),
            build_inputs_digest: self.build_inputs_digest.clone(),
            qualification_digest: self.evidence_digest.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseAdmissionCommand {
    pub qualification: NativeReleaseQualificationCommand,
    pub bundle: NativeReleaseBundleReference,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseAdmissionReceipt {
    pub command: NativeReleaseAdmissionCommand,
    pub bundle_payload: NativeReleaseBundlePayload,
    pub payload_digest: String,
}

#[async_trait]
pub trait NativeReleaseBundleVerifier: Send + Sync {
    /// Check exact immutable bundle subject, distinct signature, referrer,
    /// and complete bounded payload under current independent policy.
    async fn verify_bundle(
        &self,
        publication: &NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        bundle: &NativeReleaseBundleReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError>;
}

#[async_trait]
impl<V: NativeReleaseBundleVerifier + ?Sized> NativeReleaseBundleVerifier for std::sync::Arc<V> {
    async fn verify_bundle(
        &self,
        publication: &NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        bundle: &NativeReleaseBundleReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        (**self).verify_bundle(publication, authority, bundle).await
    }
}

/// Admission is a separate privileged action. Capability to inspect or
/// qualify a candidate is not permission to record an install candidate.
#[async_trait]
pub trait NativeReleaseAdmissionAuthorizer: NativeReleaseQualificationAuthorizer {
    async fn authorize_admission(
        &self,
        transaction: &DatabaseTransaction,
        command: &NativeReleaseAdmissionCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError>;
}

impl<
    A: NativeReleaseAdmissionAuthorizer,
    V: NativeReleaseEvidenceVerifier + NativeReleaseBundleVerifier,
> NativeReleaseQualificationService<A, V>
{
    /// Requalify the candidate and current policy; verify the independently
    /// signed exact complete role manifest; settle one immutable owner
    /// receipt. The supplied command can never assert tests or policy success.
    /// Exact replay re-verifies all signed inputs under current authority.
    pub async fn admit(
        &self,
        command: NativeReleaseAdmissionCommand,
    ) -> Result<NativeReleaseAdmissionReceipt, NativeServerPublicationError> {
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        let admission_authority = self.authorizer.authorize_admission(&tx, &command).await?;
        validate_authority(&admission_authority)?;
        tx.commit().await?;
        let qualification = self.qualify(command.qualification.clone()).await?;
        if admission_authority != qualification.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        command
            .bundle
            .validate_for(qualification.publication(), qualification.command())?;
        let expected = qualification.bundle_payload();
        // Refuse an unreserved or substituted attempt before fetching the
        // complete bundle. Qualification alone never authorizes signing.
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        let current_authority = self.authorizer.authorize_admission(&tx, &command).await?;
        let current =
            fenced_input_with_authority(tx, &command.qualification, true, current_authority)
                .await?;
        if current.authority != qualification.authority
            || current.receipt != qualification.publication
            || current.source.release_input().execution_plan() != &qualification.plan
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        publication::require_reservation(&current.tx, &qualification).await?;
        current.tx.commit().await?;
        let bytes = self
            .verifier
            .verify_bundle(
                qualification.publication(),
                &qualification.authority().publication,
                &command.bundle,
            )
            .await?;
        if bytes != expected.encode()? {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        let current_authority = self.authorizer.authorize_admission(&tx, &command).await?;
        let current =
            fenced_input_with_authority(tx, &command.qualification, true, current_authority)
                .await?;
        if current.authority != qualification.authority
            || current.receipt != qualification.publication
            || current.source.release_input().execution_plan() != &qualification.plan
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let backend = SupportedBackend::new(current.tx.get_database_backend())
            .map_err(sea_orm::DbErr::from)?;
        publication::require_reservation(&current.tx, &qualification).await?;
        let receipt = NativeReleaseAdmissionReceipt {
            command,
            bundle_payload: expected,
            payload_digest: sha256_digest(&bytes),
        };
        store_exact(&current.tx, backend, &receipt).await?;
        let final_authority = self
            .authorizer
            .authorize_admission(&current.tx, &receipt.command)
            .await?;
        if final_authority != qualification.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        ensure_lease_live(&current.tx, backend, &current.lease).await?;
        current.tx.commit().await?;
        Ok(receipt)
    }
}

async fn store_exact(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    receipt: &NativeReleaseAdmissionReceipt,
) -> Result<(), NativeServerPublicationError> {
    let command = &receipt.command.qualification;
    let json =
        serde_json::to_string(receipt).map_err(|_| NativeServerPublicationError::InvalidCommand)?;
    let ids = [
        command.build_id.to_string(),
        command.publication_id.to_string(),
        command.context.idempotency_key.to_string(),
    ];
    let placeholders = (1..=4).map(|n| backend.placeholder(n)).collect::<Vec<_>>();
    let query = format!(
        "SELECT receipt_json FROM module_native_release_admissions WHERE build_id = {} OR publication_id = {} OR admission_id = {}",
        placeholders[0], placeholders[1], placeholders[2]
    );
    let read = || {
        Statement::from_sql_and_values(
            backend.db_backend(),
            &query,
            ids.iter().map(|value| value.clone().into()),
        )
    };
    let existing = tx.query_all_raw(read()).await?;
    if existing.is_empty() {
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO module_native_release_admissions (build_id,publication_id,admission_id,receipt_json) VALUES ({}) ON CONFLICT DO NOTHING",placeholders.join(", ")),
            ids.iter().cloned().chain([json.clone()]).map(Into::into),
        )).await?;
    }
    let rows = tx.query_all_raw(read()).await?;
    let [row] = rows.as_slice() else {
        return Err(NativeServerPublicationError::ReleaseConflict);
    };
    let stored: String = row.try_get("", "receipt_json")?;
    if stored != json {
        return Err(NativeServerPublicationError::ReleaseConflict);
    }
    Ok(())
}
