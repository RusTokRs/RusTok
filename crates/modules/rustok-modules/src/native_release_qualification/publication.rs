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
        self.fence_bundle_publication(&permit, true).await?;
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
        self.fence_bundle_publication(permit, false).await
    }

    async fn fence_bundle_publication(
        &self,
        permit: &NativeReleaseBundlePublication,
        reserve: bool,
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
        if reserve {
            reserve_exact(&current.tx, qualification).await?;
        } else {
            require_reservation(&current.tx, qualification).await?;
        }
        ensure_lease_live(&current.tx, backend, &current.lease).await?;
        current.tx.commit().await?;
        Ok(())
    }
}

/// The owner retains one exact current command, reviewed authority and
/// canonical payload. A lost process-local ticket cannot reopen a build
/// with another attempt UUID or a different digest.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct ReservedBundle {
    pub(super) command: NativeReleaseQualificationCommand,
    pub(super) authority: NativeReleaseQualificationAuthority,
    pub(super) payload: NativeReleaseBundlePayload,
    pub(super) digest: String,
}

impl ReservedBundle {
    fn exact(
        qualification: &NativeReleaseQualification,
    ) -> Result<Self, NativeServerPublicationError> {
        let payload = qualification.bundle_payload();
        let digest = sha256_digest(&payload.encode()?);
        Ok(Self {
            command: qualification.command.clone(),
            authority: qualification.authority.clone(),
            payload,
            digest,
        })
    }
}

pub(super) async fn read_reservation(
    tx: &DatabaseTransaction,
    build_id: Uuid,
) -> Result<Option<ReservedBundle>, NativeServerPublicationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT publication_id,admission_id,attempt_id,command_json,authority_json,payload_json,payload_digest FROM module_native_release_bundle_intents WHERE build_id={}", backend.placeholder(1)),
        [build_id.to_string().into()],
    )).await?;
    row.map(|row| {
        let command_json: String = row.try_get("", "command_json")?;
        let authority_json: String = row.try_get("", "authority_json")?;
        let payload_json: String = row.try_get("", "payload_json")?;
        if command_json.len() > 32 * 1024
            || authority_json.len() > 32 * 1024
            || payload_json.len() as u64 > MAX_NATIVE_RELEASE_BUNDLE_BYTES
        {
            return Err(NativeServerPublicationError::ReleaseConflict);
        }
        let command: NativeReleaseQualificationCommand = serde_json::from_str(&command_json)
            .map_err(|_| NativeServerPublicationError::ReleaseConflict)?;
        let authority: NativeReleaseQualificationAuthority = serde_json::from_str(&authority_json)
            .map_err(|_| NativeServerPublicationError::ReleaseConflict)?;
        let payload: NativeReleaseBundlePayload = serde_json::from_str(&payload_json)
            .map_err(|_| NativeServerPublicationError::ReleaseConflict)?;
        let digest: String = row.try_get("", "payload_digest")?;
        if command.build_id != build_id
            || command.attempt_id.is_nil()
            || command.publication_id.to_string() != row.try_get::<String>("", "publication_id")?
            || command.context.idempotency_key.to_string()
                != row.try_get::<String>("", "admission_id")?
            || command.attempt_id.to_string() != row.try_get::<String>("", "attempt_id")?
            || payload.attempt_id != command.attempt_id
            || sha256_digest(&payload.encode()?) != digest
        {
            return Err(NativeServerPublicationError::ReleaseConflict);
        }
        Ok(ReservedBundle {
            command,
            authority,
            payload,
            digest,
        })
    })
    .transpose()
}

pub(super) async fn require_reservation(
    tx: &DatabaseTransaction,
    qualification: &NativeReleaseQualification,
) -> Result<(), NativeServerPublicationError> {
    let expected = ReservedBundle::exact(qualification)?;
    if read_reservation(tx, expected.command.build_id)
        .await?
        .as_ref()
        != Some(&expected)
    {
        return Err(NativeServerPublicationError::ReleaseConflict);
    }
    Ok(())
}

async fn reserve_exact(
    tx: &DatabaseTransaction,
    qualification: &NativeReleaseQualification,
) -> Result<(), NativeServerPublicationError> {
    let expected = ReservedBundle::exact(qualification)?;
    let command = &expected.command;
    if let Some(existing) = read_reservation(tx, command.build_id).await? {
        return if existing == expected {
            Ok(())
        } else {
            Err(NativeServerPublicationError::ReleaseConflict)
        };
    }
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let arguments = (1..=8)
        .map(|i| backend.placeholder(i))
        .collect::<Vec<_>>()
        .join(", ");
    let command_json =
        serde_json::to_string(command).map_err(|_| NativeServerPublicationError::InvalidCommand)?;
    let authority_json = serde_json::to_string(&expected.authority)
        .map_err(|_| NativeServerPublicationError::InvalidCommand)?;
    let payload_json = serde_json::to_string(&expected.payload)
        .map_err(|_| NativeServerPublicationError::InvalidCommand)?;
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("INSERT INTO module_native_release_bundle_intents (build_id,publication_id,admission_id,attempt_id,command_json,authority_json,payload_json,payload_digest) VALUES ({arguments}) ON CONFLICT DO NOTHING"),
        [command.build_id.to_string().into(), command.publication_id.to_string().into(), command.context.idempotency_key.to_string().into(), command.attempt_id.to_string().into(), command_json.into(), authority_json.into(), payload_json.into(), expected.digest.into()],
    )).await?;
    require_reservation(tx, qualification).await
}
