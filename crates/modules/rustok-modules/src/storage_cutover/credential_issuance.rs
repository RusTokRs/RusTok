//! Non-serving, one-shot storage credential issuance reservations.
use super::{ArtifactStorageCutoverService, conflict, lock_credential_fence_drain, store_error};
use crate::{ModuleInstallationError, backend::SupportedBackend};
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCredentialIssuance {
    pub issuance_id: Uuid,
    pub principal_id: Uuid,
    pub drain_id: Uuid,
    pub plan_id: Uuid,
    /// Commitment to the exact reviewed request, including target, scope and
    /// requested lifetime. No secret values may enter this commitment.
    pub request_digest: String,
    pub issuer_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCredentialIssuanceReceipt {
    pub issuance: StorageCredentialIssuance,
    pub recorded_at: DateTime<Utc>,
}

/// Trusted offline attestation that the exact issuance can no longer
/// produce credentials and none of its credentials remain effective.
/// An elapsed local deadline or a successful provider response is insufficient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCredentialSettlement {
    pub issuance: StorageCredentialIssuance,
    pub evidence_id: Uuid,
    pub evidence_digest: String,
    pub attestor_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCredentialSettlementReceipt {
    pub settlement: StorageCredentialSettlement,
    pub recorded_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCredentialIssuanceRecord {
    pub reservation: StorageCredentialIssuanceReceipt,
    pub settlement: Option<StorageCredentialSettlementReceipt>,
}

async fn ensure_visibility(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
) -> Result<(), ModuleInstallationError> {
    if backend == SupportedBackend::Postgres {
        let row = tx.query_one_raw(Statement::from_string(backend.db_backend(),
            "SELECT row_security_active('module_artifact_storage_principals'::regclass)
                 OR row_security_active('module_artifact_storage_principal_retirements'::regclass)
                 OR row_security_active('module_artifact_storage_credential_issuances'::regclass)
                 OR row_security_active('module_artifact_storage_credential_settlements'::regclass) AS incomplete",
        )).await.map_err(store_error)?.ok_or_else(|| store_error("issuance visibility check returned no row"))?;
        if row.try_get::<bool>("", "incomplete").map_err(store_error)? {
            return Err(store_error(
                "storage credential issuance requires complete visibility",
            ));
        }
    }
    Ok(())
}

fn validate(command: &StorageCredentialIssuance) -> Result<(), ModuleInstallationError> {
    if [
        command.issuance_id,
        command.principal_id,
        command.drain_id,
        command.plan_id,
        command.issuer_id,
    ]
    .iter()
    .any(Uuid::is_nil)
        || !crate::installation::valid_digest(&command.request_digest)
    {
        return Err(conflict("invalid storage credential issuance identity"));
    }
    Ok(())
}

async fn load(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    issuance_id: Uuid,
) -> Result<Option<StorageCredentialIssuanceRecord>, ModuleInstallationError> {
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT i.principal_id,i.drain_id,i.plan_id,i.request_digest,i.issuer_id,i.recorded_at,
                        s.evidence_id,s.evidence_digest,s.attestor_id,s.recorded_at AS settled_at
                 FROM module_artifact_storage_credential_issuances i
                 LEFT JOIN module_artifact_storage_credential_settlements s ON s.issuance_id=i.issuance_id
                    AND s.principal_id=i.principal_id AND s.drain_id=i.drain_id AND s.plan_id=i.plan_id
                 WHERE i.issuance_id={}", backend.placeholder(1)),
        vec![backend.uuid_value(issuance_id)],
    )).await.map_err(store_error)?;
    row.map(|row| {
        let issuance = StorageCredentialIssuance {
            issuance_id,
            principal_id: backend
                .uuid_from_row(&row, "principal_id")
                .map_err(store_error)?,
            drain_id: backend
                .uuid_from_row(&row, "drain_id")
                .map_err(store_error)?,
            plan_id: backend
                .uuid_from_row(&row, "plan_id")
                .map_err(store_error)?,
            request_digest: row.try_get("", "request_digest").map_err(store_error)?,
            issuer_id: backend
                .uuid_from_row(&row, "issuer_id")
                .map_err(store_error)?,
        };
        validate(&issuance)?;
        let recorded_at = backend
            .datetime_from_row(&row, "recorded_at")
            .map_err(store_error)?;
        let settlement = match (
            backend
                .optional_uuid_from_row(&row, "evidence_id")
                .map_err(store_error)?,
            row.try_get::<Option<String>>("", "evidence_digest")
                .map_err(store_error)?,
            backend
                .optional_uuid_from_row(&row, "attestor_id")
                .map_err(store_error)?,
            backend
                .optional_datetime_from_row(&row, "settled_at")
                .map_err(store_error)?,
        ) {
            (None, None, None, None) => None,
            (Some(evidence_id), Some(evidence_digest), Some(attestor_id), Some(at))
                if at >= recorded_at
                    && !evidence_id.is_nil()
                    && !attestor_id.is_nil()
                    && attestor_id != issuance.issuer_id
                    && evidence_digest != issuance.request_digest
                    && crate::installation::valid_digest(&evidence_digest) =>
            {
                Some(StorageCredentialSettlementReceipt {
                    settlement: StorageCredentialSettlement {
                        issuance: issuance.clone(),
                        evidence_id,
                        evidence_digest,
                        attestor_id,
                    },
                    recorded_at: at,
                })
            }
            _ => return Err(store_error("inconsistent storage credential settlement")),
        };
        Ok(StorageCredentialIssuanceRecord {
            reservation: StorageCredentialIssuanceReceipt {
                issuance,
                recorded_at,
            },
            settlement,
        })
    })
    .transpose()
}

impl ArtifactStorageCutoverService {
    /// Reserve a single new issuance identity. This is a local maintenance
    /// reservation, NOT a provider dispatch permit or serving activation.
    /// Never replay as a fresh reservation, even when the previous outcome
    /// was lost. Query the journal and reconcile instead.
    pub async fn reserve_storage_credential_issuance(
        &self,
        command: StorageCredentialIssuance,
    ) -> Result<StorageCredentialIssuanceReceipt, ModuleInstallationError> {
        validate(&command)?;
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        lock_credential_fence_drain(&tx, backend, command.drain_id).await?;
        if load(&tx, backend, command.issuance_id).await?.is_some() {
            return Err(conflict(
                "storage credential issuance identity already reserved; reconcile instead",
            ));
        }
        let p = backend.placeholder_prefix();
        let result = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_storage_credential_issuances
                (issuance_id,principal_id,drain_id,plan_id,request_digest,issuer_id,recorded_at)
                VALUES ({p}1,{p}2,{p}3,{p}4,{p}5,{p}6,{p}7)"
                ),
                vec![
                    backend.uuid_value(command.issuance_id),
                    backend.uuid_value(command.principal_id),
                    backend.uuid_value(command.drain_id),
                    backend.uuid_value(command.plan_id),
                    command.request_digest.clone().into(),
                    backend.uuid_value(command.issuer_id),
                    backend.datetime_value(self.infrastructure.now()),
                ],
            ))
            .await
            .map_err(store_error)?;
        if result.rows_affected() != 1 {
            return Err(store_error("storage credential issuance not recorded"));
        }
        let record = load(&tx, backend, command.issuance_id)
            .await?
            .ok_or_else(|| store_error("storage credential issuance disappeared"))?;
        if record.reservation.issuance != command || record.settlement.is_some() {
            return Err(store_error(
                "storage credential issuance contradicts reservation",
            ));
        }
        tx.commit().await.map_err(store_error)?;
        Ok(record.reservation)
    }

    /// Exact independent evidence only; may settle after principal retirement.
    /// No provider calls occur, and neither expiry nor a retry creates proof.
    pub async fn settle_storage_credential_issuance(
        &self,
        command: StorageCredentialSettlement,
    ) -> Result<StorageCredentialSettlementReceipt, ModuleInstallationError> {
        validate(&command.issuance)?;
        if command.evidence_id.is_nil()
            || command.attestor_id.is_nil()
            || command.attestor_id == command.issuance.issuer_id
            || command.evidence_digest == command.issuance.request_digest
            || !crate::installation::valid_digest(&command.evidence_digest)
        {
            return Err(conflict(
                "invalid independent storage credential settlement evidence",
            ));
        }
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        lock_credential_fence_drain(&tx, backend, command.issuance.drain_id).await?;
        let record = load(&tx, backend, command.issuance.issuance_id)
            .await?
            .ok_or_else(|| conflict("storage credential issuance is not reserved"))?;
        if record.reservation.issuance != command.issuance {
            return Err(conflict("storage credential settlement binding mismatch"));
        }
        let receipt = if let Some(existing) = record.settlement {
            if existing.settlement != command {
                return Err(conflict(
                    "storage credential settlement conflicts with permanent receipt",
                ));
            }
            existing
        } else {
            let p = backend.placeholder_prefix();
            let issuance = &command.issuance;
            let result = tx.execute_raw(Statement::from_sql_and_values(backend.db_backend(),
                format!("INSERT INTO module_artifact_storage_credential_settlements
                    (issuance_id,principal_id,drain_id,plan_id,evidence_id,evidence_digest,attestor_id,recorded_at)
                    VALUES ({p}1,{p}2,{p}3,{p}4,{p}5,{p}6,{p}7,{p}8)"),
                vec![backend.uuid_value(issuance.issuance_id), backend.uuid_value(issuance.principal_id),
                    backend.uuid_value(issuance.drain_id), backend.uuid_value(issuance.plan_id),
                    backend.uuid_value(command.evidence_id), command.evidence_digest.clone().into(),
                    backend.uuid_value(command.attestor_id), backend.datetime_value(self.infrastructure.now())],
            )).await.map_err(store_error)?;
            if result.rows_affected() != 1 {
                return Err(store_error("storage credential settlement not recorded"));
            }
            let receipt = load(&tx, backend, issuance.issuance_id)
                .await?
                .and_then(|record| record.settlement)
                .ok_or_else(|| store_error("storage credential settlement disappeared"))?;
            if receipt.settlement != command {
                return Err(store_error(
                    "storage credential settlement contradicts evidence",
                ));
            }
            receipt
        };
        tx.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    /// Read exact recovery evidence; does not mint a new reservation.
    pub async fn storage_credential_issuance(
        &self,
        issuance_id: Uuid,
    ) -> Result<Option<StorageCredentialIssuanceRecord>, ModuleInstallationError> {
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        let record = load(&tx, backend, issuance_id).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(record)
    }
}
