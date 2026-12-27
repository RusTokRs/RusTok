//! Owner-issued, non-serializable permission to publish the exact qualified
//! complete role manifest. A qualification-only actor cannot acquire signing
//! authority, and a publication permit cannot grant admission or installation.
use super::*;

/// Separate current platform action: authorize publishing/signing the exact
/// independently reviewed bundle. The host must not derive this grant from
/// the worker's claim, qualification-only permission or a posted verdict.
#[async_trait]
pub trait NativeReleaseBundlePublicationAuthorizer: NativeReleaseQualificationAuthorizer {
    async fn authorize_bundle_publication(
        &self,
        transaction: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError>;
}

/// Only the owner may create this ephemeral witness. A publisher must recheck
/// it at each external side-effect boundary. No deserializer/constructor
/// accepts potentially fabricated or historical qualification bytes.
pub struct NativeReleaseBundlePublication {
    qualification: NativeReleaseQualification,
}

impl NativeReleaseBundlePublication {
    pub fn qualification(&self) -> &NativeReleaseQualification {
        &self.qualification
    }

    pub fn payload(&self) -> NativeReleaseBundlePayload {
        self.qualification.bundle_payload()
    }
}

impl<A: NativeReleaseBundlePublicationAuthorizer, V: NativeReleaseEvidenceVerifier>
    NativeReleaseQualificationService<A, V>
{
    /// Require the distinct publisher action before expensive external
    /// verification, then compare current publisher and qualification policy.
    pub async fn prepare_bundle_publication(
        &self,
        command: NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseBundlePublication, NativeServerPublicationError> {
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        let authority = self
            .authorizer
            .authorize_bundle_publication(&tx, &command)
            .await?;
        validate_authority(&authority)?;
        tx.commit().await?;
        let qualification = self.qualify(command).await?;
        if authority != *qualification.authority() {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let permit = NativeReleaseBundlePublication { qualification };
        self.ensure_bundle_publication_current(&permit).await?;
        Ok(permit)
    }

    /// Recheck against owner-read source, receipt, current policy and live
    /// lease without retaining database locks during registry/KMS I/O.
    /// External I/O can already be in flight when authority changes; this
    /// fence prevents *subsequent* stages and admission after a refusal.
    pub async fn ensure_bundle_publication_current(
        &self,
        permit: &NativeReleaseBundlePublication,
    ) -> Result<(), NativeServerPublicationError> {
        let qualification = permit.qualification();
        let command = qualification.command();
        let tx = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&tx).await?;
        let authority = self
            .authorizer
            .authorize_bundle_publication(&tx, command)
            .await?;
        let current = fenced_input_with_authority(tx, command, true, authority).await?;
        if current.authority != *qualification.authority()
            || current.receipt != *qualification.publication()
            || current.source.release_input().execution_plan() != &qualification.plan
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let final_authority = self
            .authorizer
            .authorize_bundle_publication(&current.tx, command)
            .await?;
        if final_authority != current.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let backend = SupportedBackend::new(current.tx.get_database_backend())
            .map_err(sea_orm::DbErr::from)?;
        // An already-admitted build/publication (or reused admission key)
        // cannot acquire a new signing permit even if a local journal is
        // lost. The signed journal replay goes directly through admit().
        let existing = current.tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT 1 FROM module_native_release_admissions WHERE build_id = {} OR publication_id = {} OR admission_id = {}",
                backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)
            ),
            [
                command.build_id.to_string().into(),
                command.publication_id.to_string().into(),
                command.context.idempotency_key.to_string().into(),
            ],
        )).await?;
        if existing.is_some() {
            return Err(NativeServerPublicationError::ReleaseConflict);
        }
        ensure_lease_live(&current.tx, backend, &current.lease).await?;
        current.tx.commit().await?;
        Ok(())
    }
}
