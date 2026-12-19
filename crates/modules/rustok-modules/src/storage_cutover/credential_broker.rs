//! Non-serving owner broker boundary. A durable dispatch is not provider-side revocation.
use super::{
    ArtifactStorageCutoverService, StorageCredentialIssuance, conflict,
    lock_credential_fence_drain, store_error,
};
use crate::{ModuleInstallationError, backend::SupportedBackend};
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use std::time::Duration;
use uuid::Uuid;

const PROVIDER_CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// The deployment-owned adapter must verify the exact immutable provider
/// identity and reviewed request commitment (target, scope, lifetime), then
/// perform one provider call. No automatic retries or detached dispatch.
/// This is a trusted maintenance port, never a browser or worker-supplied adapter.
#[async_trait::async_trait]
pub trait StorageCredentialProvider: Send + Sync {
    type Credential: Send;

    async fn issue_once(
        &self,
        request: &StorageCredentialIssuance,
        identity_digest: &str,
    ) -> Result<Self::Credential, StorageCredentialProviderError>;
}

/// Deliberately redacted: failure may hide a completed provider effect.
#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("storage credential provider outcome is uncertain")]
pub struct StorageCredentialProviderError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageCredentialDispatchOutcome {
    ResponseAdmitted,
    ResponseDiscarded,
    Uncertain,
}

impl StorageCredentialDispatchOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::ResponseAdmitted => "response_admitted",
            Self::ResponseDiscarded => "response_discarded",
            Self::Uncertain => "uncertain",
        }
    }
}

/// Local observation only; even an admitted response may never reach the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageCredentialDispatchRecord {
    pub issuance_id: Uuid,
    pub dispatched_at: DateTime<Utc>,
    pub outcome: Option<StorageCredentialDispatchOutcome>,
    pub returned_at: Option<DateTime<Utc>>,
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
                 OR row_security_active('module_artifact_storage_credential_settlements'::regclass)
                 OR row_security_active('module_artifact_storage_credential_dispatches'::regclass)
                 OR row_security_active('module_artifact_storage_credential_returns'::regclass) AS incomplete",
        )).await.map_err(store_error)?.ok_or_else(|| store_error("dispatch visibility check returned no row"))?;
        if row.try_get::<bool>("", "incomplete").map_err(store_error)? {
            return Err(store_error(
                "storage credential dispatch requires complete visibility",
            ));
        }
    }
    Ok(())
}

async fn load(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    issuance_id: Uuid,
) -> Result<Option<StorageCredentialDispatchRecord>, ModuleInstallationError> {
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT a.recorded_at AS dispatched_at,b.outcome,b.recorded_at AS returned_at
                 FROM module_artifact_storage_credential_dispatches a
                 LEFT JOIN module_artifact_storage_credential_returns b ON b.issuance_id=a.issuance_id
                    AND b.principal_id=a.principal_id AND b.drain_id=a.drain_id AND b.plan_id=a.plan_id
                 WHERE a.issuance_id={}", backend.placeholder(1)),
        vec![backend.uuid_value(issuance_id)],
    )).await.map_err(store_error)?;
    row.map(|row| {
        let dispatched_at = backend
            .datetime_from_row(&row, "dispatched_at")
            .map_err(store_error)?;
        let returned_at = backend
            .optional_datetime_from_row(&row, "returned_at")
            .map_err(store_error)?;
        let outcome: Option<String> = row.try_get("", "outcome").map_err(store_error)?;
        let outcome = match (outcome.as_deref(), returned_at) {
            (None, None) => None,
            (Some(value), Some(at)) if at >= dispatched_at => Some(match value {
                "response_admitted" => StorageCredentialDispatchOutcome::ResponseAdmitted,
                "response_discarded" => StorageCredentialDispatchOutcome::ResponseDiscarded,
                "uncertain" => StorageCredentialDispatchOutcome::Uncertain,
                _ => return Err(store_error("invalid storage credential dispatch outcome")),
            }),
            _ => {
                return Err(store_error(
                    "inconsistent storage credential dispatch return",
                ));
            }
        };
        Ok(StorageCredentialDispatchRecord {
            issuance_id,
            dispatched_at,
            outcome,
            returned_at,
        })
    })
    .transpose()
}

fn dispatch_outcome(
    has_response: bool,
    admitted: bool,
    globally_allowed: bool,
) -> StorageCredentialDispatchOutcome {
    match (has_response, admitted, globally_allowed) {
        (true, true, true) => StorageCredentialDispatchOutcome::ResponseAdmitted,
        (true, false, _) => StorageCredentialDispatchOutcome::ResponseDiscarded,
        _ => StorageCredentialDispatchOutcome::Uncertain,
    }
}

// Private, non-Clone capability. The only constructor follows a fresh
// reservation and a committed dispatch marker. Never exposed as an API.
struct DispatchPermit {
    request: StorageCredentialIssuance,
    identity_digest: String,
}

impl ArtifactStorageCutoverService {
    async fn admit_credential_dispatch(
        &self,
        request: StorageCredentialIssuance,
        issuer: Option<&str>,
    ) -> Result<DispatchPermit, ModuleInstallationError> {
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        lock_credential_fence_drain(&tx, backend, request.drain_id).await?;
        let p = backend.placeholder_prefix();
        let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("SELECT p.identity_digest FROM module_artifact_storage_credential_issuances i
                     JOIN module_artifact_storage_principals p ON p.principal_id=i.principal_id
                       AND p.drain_id=i.drain_id AND p.plan_id=i.plan_id
                     WHERE i.issuance_id={p}1 AND i.principal_id={p}2 AND i.drain_id={p}3
                       AND i.plan_id={p}4 AND i.request_digest={p}5 AND i.issuer_id={p}6
                       AND p.purpose='generation'
                       AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements r WHERE r.principal_id=p.principal_id)
                       AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements s WHERE s.issuance_id=i.issuance_id)"),
            vec![backend.uuid_value(request.issuance_id), backend.uuid_value(request.principal_id),
                backend.uuid_value(request.drain_id), backend.uuid_value(request.plan_id),
                request.request_digest.clone().into(), backend.uuid_value(request.issuer_id)],
        )).await.map_err(store_error)?.ok_or_else(|| conflict("storage credential dispatch lost admission"))?;
        let identity_digest: String = row.try_get("", "identity_digest").map_err(store_error)?;
        if !crate::installation::valid_digest(&identity_digest) {
            return Err(store_error("invalid storage principal identity commitment"));
        }
        if let Some(issuer) = issuer {
            super::principal_purpose::bind_generation_issuer_on(
                &tx,
                backend,
                &request,
                &identity_digest,
                issuer,
            )
            .await
            .map_err(store_error)?;
        }
        let inserted = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_storage_credential_dispatches
                     (issuance_id,principal_id,drain_id,plan_id,recorded_at)
                     VALUES ({p}1,{p}2,{p}3,{p}4,{p}5)"
                ),
                vec![
                    backend.uuid_value(request.issuance_id),
                    backend.uuid_value(request.principal_id),
                    backend.uuid_value(request.drain_id),
                    backend.uuid_value(request.plan_id),
                    backend.datetime_value(self.infrastructure.now()),
                ],
            ))
            .await
            .map_err(store_error)?;
        if inserted.rows_affected() != 1 {
            return Err(store_error("storage credential dispatch not recorded"));
        }
        let observed = load(&tx, backend, request.issuance_id)
            .await?
            .ok_or_else(|| store_error("storage credential dispatch disappeared"))?;
        if observed.outcome.is_some() {
            return Err(store_error(
                "new storage credential dispatch already returned",
            ));
        }
        tx.commit().await.map_err(store_error)?;
        Ok(DispatchPermit {
            request,
            identity_digest,
        })
    }

    async fn record_credential_dispatch_return(
        &self,
        permit: DispatchPermit,
        has_response: bool,
        issuer: Option<&str>,
    ) -> Result<StorageCredentialDispatchOutcome, ModuleInstallationError> {
        let request = permit.request;
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        lock_credential_fence_drain(&tx, backend, request.drain_id).await?;
        let p = backend.placeholder_prefix();
        let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
            format!("SELECT EXISTS (SELECT 1 FROM module_artifact_storage_principals p
                       WHERE p.principal_id={p}1 AND p.drain_id={p}2 AND p.plan_id={p}3
                         AND p.purpose='generation' AND p.identity_digest={p}4)
                     AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_retirements WHERE principal_id={p}1)
                     AND NOT EXISTS (SELECT 1 FROM module_artifact_storage_credential_settlements WHERE issuance_id={p}5) AS admitted"),
            vec![backend.uuid_value(request.principal_id), backend.uuid_value(request.drain_id),
                backend.uuid_value(request.plan_id), permit.identity_digest.clone().into(),
                backend.uuid_value(request.issuance_id)],
        )).await.map_err(store_error)?.ok_or_else(|| store_error("storage credential return admission missing"))?;
        let admitted: bool = row.try_get("", "admitted").map_err(store_error)?;
        // A globally denied but locally valid response is uncertain under
        // the existing SQL return contract; never release its secret.
        let globally_allowed = if let Some(issuer) = issuer {
            super::principal_history::allowed_on(
                &tx,
                backend,
                &permit.identity_digest,
                "generation",
            )
            .await
            .map_err(store_error)?
                && super::principal_history::allowed_on(&tx, backend, issuer, "generation_issuer")
                    .await
                    .map_err(store_error)?
        } else {
            true
        };
        let outcome = dispatch_outcome(has_response, admitted, globally_allowed);
        let inserted = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_storage_credential_returns
                     (issuance_id,principal_id,drain_id,plan_id,outcome,recorded_at)
                     VALUES ({p}1,{p}2,{p}3,{p}4,{p}5,{p}6)"
                ),
                vec![
                    backend.uuid_value(request.issuance_id),
                    backend.uuid_value(request.principal_id),
                    backend.uuid_value(request.drain_id),
                    backend.uuid_value(request.plan_id),
                    outcome.as_str().into(),
                    backend.datetime_value(self.infrastructure.now()),
                ],
            ))
            .await
            .map_err(store_error)?;
        if inserted.rows_affected() != 1 {
            return Err(store_error(
                "storage credential dispatch return not recorded",
            ));
        }
        let observed = load(&tx, backend, request.issuance_id)
            .await?
            .ok_or_else(|| store_error("storage credential dispatch return disappeared"))?;
        if observed.outcome != Some(outcome) {
            return Err(store_error(
                "storage credential dispatch return contradicts outcome",
            ));
        }
        tx.commit().await.map_err(store_error)?;
        Ok(outcome)
    }

    /// Offline broker entry point. Commit reservation and dispatch before
    /// external I/O; no retry on timeout, cancellation or uncertain commit.
    /// A retirement that wins before dispatch admission rejects the call.
    /// One that wins before response admission prevents returning the secret.
    /// Already-admitted external requests still need provider-side fencing.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn issue_storage_credential<P: StorageCredentialProvider>(
        &self,
        request: StorageCredentialIssuance,
        provider: &P,
    ) -> Result<P::Credential, ModuleInstallationError> {
        self.issue_storage_credential_once(request, provider, None)
            .await
    }

    // Production calls only through the concrete AWS adapter after the
    // authenticated principal inventory gate. Generic providers are test-only.
    pub(super) async fn issue_storage_credential_once<P: StorageCredentialProvider>(
        &self,
        request: StorageCredentialIssuance,
        provider: &P,
        issuer: Option<&str>,
    ) -> Result<P::Credential, ModuleInstallationError> {
        #[cfg(not(any(test, feature = "test-support")))]
        if issuer.is_none() {
            return Err(conflict("authenticated storage issuer required"));
        }
        let reservation = self.reserve_storage_credential_issuance(request).await?;
        let permit = self
            .admit_credential_dispatch(reservation.issuance, issuer)
            .await?;
        let response = tokio::time::timeout(
            PROVIDER_CALL_TIMEOUT,
            provider.issue_once(&permit.request, &permit.identity_digest),
        )
        .await;
        let credential = match response {
            Ok(Ok(value)) => Some(value),
            Ok(Err(_)) | Err(_) => None,
        };
        let outcome = self
            .record_credential_dispatch_return(permit, credential.is_some(), issuer)
            .await?;
        match (outcome, credential) {
            (StorageCredentialDispatchOutcome::ResponseAdmitted, Some(value)) => Ok(value),
            (StorageCredentialDispatchOutcome::ResponseDiscarded, _) => Err(conflict(
                "storage credential response discarded; reconcile provider effect",
            )),
            _ => Err(conflict(
                "storage credential provider outcome uncertain; reconcile instead",
            )),
        }
    }

    /// Recovery observation, never a re-dispatch permit or settlement.
    pub async fn storage_credential_dispatch(
        &self,
        issuance_id: Uuid,
    ) -> Result<Option<StorageCredentialDispatchRecord>, ModuleInstallationError> {
        let (tx, backend) = self.transaction().await?;
        ensure_visibility(&tx, backend).await?;
        let record = load(&tx, backend, issuance_id).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(record)
    }
}

#[cfg(test)]
mod outcome_tests {
    use super::*;

    #[test]
    fn principal_history_denied_response_never_releases_secret() {
        use StorageCredentialDispatchOutcome::*;
        assert_eq!(dispatch_outcome(true, true, true), ResponseAdmitted);
        assert_eq!(dispatch_outcome(true, true, false), Uncertain);
        assert_eq!(dispatch_outcome(true, false, false), ResponseDiscarded);
        assert_eq!(dispatch_outcome(false, true, true), Uncertain);
    }
}
