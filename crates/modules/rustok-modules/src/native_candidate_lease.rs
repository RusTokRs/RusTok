//! Native candidate lease issuance. These records are not a build receipt or
//! authority to sign, publish, or activate a release.

use async_trait::async_trait;
use rustok_build_source::CasArchiveStore;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryResult, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backend::{SupportedBackend, begin_fenced_transaction, set_platform_scope};
use crate::native_candidate_admission::{read_bound_source, verify_source_overlay};
use crate::{NativeCandidateBuildAdmissionError, NativeCandidateSource};

const LEASE_MILLIS: i64 = 15 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeCandidateLeaseRequest {
    pub build_id: Uuid,
    pub request_id: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeCandidateLease {
    pub build_id: Uuid,
    pub request_id: Uuid,
    pub worker_id: Uuid,
    pub lease_id: Uuid,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
}

pub struct NativeCandidateWork {
    lease: NativeCandidateLease,
    source: NativeCandidateSource,
}

impl NativeCandidateWork {
    pub fn lease(&self) -> &NativeCandidateLease {
        &self.lease
    }

    pub fn source(&self) -> &NativeCandidateSource {
        &self.source
    }
}

#[derive(Debug, Error)]
pub enum NativeCandidateLeaseError {
    #[error("native candidate lease requires a non-nil build and request id")]
    InvalidRequest,
    #[error("native candidate worker is not authorized")]
    Unauthorized,
    #[error("native candidate already has an active lease")]
    Busy,
    #[error("native candidate lease request belongs to another build or worker")]
    RequestConflict,
    #[error("native candidate lease is no longer live")]
    Expired,
    #[error("native candidate input changed during lease preparation")]
    InputChanged,
    #[error("native candidate lease clock or stored lease is invalid")]
    InvalidLease,
    #[error(transparent)]
    Source(#[from] NativeCandidateBuildAdmissionError),
    #[error("native candidate lease store failed: {0}")]
    Store(#[from] sea_orm::DbErr),
}

/// Returns the authenticated worker identity, never an identity taken from
/// the request. The adapter holds that authority through transaction commit.
#[async_trait]
pub trait NativeCandidateLeaseAuthorizer: Send + Sync {
    async fn authorize_native_candidate_lease(
        &self,
        transaction: &DatabaseTransaction,
        request: &NativeCandidateLeaseRequest,
    ) -> Result<Uuid, NativeCandidateLeaseError>;
}

pub struct NativeCandidateLeaseService<A> {
    db: DatabaseConnection,
    authorizer: A,
    source_cas: CasArchiveStore,
}

impl<A: NativeCandidateLeaseAuthorizer> NativeCandidateLeaseService<A> {
    pub(crate) fn new(db: DatabaseConnection, authorizer: A, source_cas: CasArchiveStore) -> Self {
        Self {
            db,
            authorizer,
            source_cas,
        }
    }

    /// Claim one admitted candidate by id. Do not retain database locks while
    /// verifying the CAS object. Reacquire worker and composition authority
    /// at the write boundary instead.
    pub async fn claim(
        &self,
        request: NativeCandidateLeaseRequest,
    ) -> Result<NativeCandidateWork, NativeCandidateLeaseError> {
        if request.build_id.is_nil() || request.request_id.is_nil() {
            return Err(NativeCandidateLeaseError::InvalidRequest);
        }

        let (transaction, worker_id) = self.authorize(&request).await?;
        let source = read_bound_source(&transaction, request.build_id, false).await?;
        transaction.commit().await?;
        verify_source_overlay(&self.source_cas, &source).await?;

        let (transaction, current_worker_id) = self.authorize(&request).await?;
        if worker_id != current_worker_id {
            return Err(NativeCandidateLeaseError::Unauthorized);
        }
        let current = read_bound_source(&transaction, request.build_id, true).await?;
        if current.admission() != source.admission() {
            return Err(NativeCandidateLeaseError::InputChanged);
        }

        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(sea_orm::DbErr::from)?;
        let now_ms = database_time_ms(&transaction, backend).await?;
        let lease = issue_lease(&transaction, backend, request, worker_id, now_ms).await?;
        transaction.commit().await?;
        Ok(NativeCandidateWork {
            lease,
            source: current,
        })
    }

    async fn authorize(
        &self,
        request: &NativeCandidateLeaseRequest,
    ) -> Result<(DatabaseTransaction, Uuid), NativeCandidateLeaseError> {
        let transaction = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&transaction).await?;
        let worker = self
            .authorizer
            .authorize_native_candidate_lease(&transaction, request)
            .await?;
        if worker.is_nil() {
            return Err(NativeCandidateLeaseError::Unauthorized);
        }
        Ok((transaction, worker))
    }
}

async fn database_time_ms(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
) -> Result<i64, NativeCandidateLeaseError> {
    let sql = match backend {
        SupportedBackend::Postgres => {
            "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint AS now_ms"
        }
        SupportedBackend::Sqlite => {
            "SELECT CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER) AS now_ms"
        }
    };
    let ms: i64 = transaction
        .query_one_raw(Statement::from_string(backend.db_backend(), sql))
        .await?
        .ok_or(NativeCandidateLeaseError::InvalidLease)?
        .try_get("", "now_ms")?;
    if ms <= 0 {
        return Err(NativeCandidateLeaseError::InvalidLease);
    }
    Ok(ms)
}

// The serving row, admitted parent, and durable build are already fenced.
async fn issue_lease(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: NativeCandidateLeaseRequest,
    worker_id: Uuid,
    now_ms: i64,
) -> Result<NativeCandidateLease, NativeCandidateLeaseError> {
    let latest = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT expires_at_ms FROM module_native_candidate_build_leases
                 WHERE build_id = {} ORDER BY expires_at_ms DESC LIMIT 1",
                backend.placeholder(1)
            ),
            [request.build_id.to_string().into()],
        ))
        .await?;
    let latest_expiry = latest
        .map(|row| row.try_get::<i64>("", "expires_at_ms"))
        .transpose()?;

    let replay = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT lease_id, request_id, build_id, worker_id, issued_at_ms, expires_at_ms
                 FROM module_native_candidate_build_leases WHERE request_id = {}",
                backend.placeholder(1)
            ),
            [request.request_id.to_string().into()],
        ))
        .await?;
    if let Some(row) = replay {
        let lease = decode_lease(&row)?;
        if lease.build_id != request.build_id || lease.worker_id != worker_id {
            return Err(NativeCandidateLeaseError::RequestConflict);
        }
        // An older request must never become current again, even if the
        // database wall clock subsequently moves back into its interval.
        if latest_expiry != Some(lease.expires_at_ms)
            || !(lease.issued_at_ms..lease.expires_at_ms).contains(&now_ms)
        {
            return Err(NativeCandidateLeaseError::Expired);
        }
        return Ok(lease);
    }

    if latest_expiry.is_some_and(|expiry| expiry > now_ms) {
        return Err(NativeCandidateLeaseError::Busy);
    }

    let lease = NativeCandidateLease {
        build_id: request.build_id,
        request_id: request.request_id,
        worker_id,
        lease_id: Uuid::new_v4(),
        issued_at_ms: now_ms,
        expires_at_ms: now_ms
            .checked_add(LEASE_MILLIS)
            .ok_or(NativeCandidateLeaseError::InvalidLease)?,
    };
    let args = (1..=6)
        .map(|param| backend.placeholder(param))
        .collect::<Vec<_>>()
        .join(", ");
    let result = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_native_candidate_build_leases
                 (lease_id, request_id, build_id, worker_id, issued_at_ms, expires_at_ms)
                 VALUES ({args}) ON CONFLICT (request_id) DO NOTHING"
            ),
            [
                lease.lease_id.to_string().into(),
                lease.request_id.to_string().into(),
                lease.build_id.to_string().into(),
                lease.worker_id.to_string().into(),
                lease.issued_at_ms.into(),
                lease.expires_at_ms.into(),
            ],
        ))
        .await?;
    if result.rows_affected() != 1 {
        return Err(NativeCandidateLeaseError::RequestConflict);
    }
    Ok(lease)
}

fn decode_lease(row: &QueryResult) -> Result<NativeCandidateLease, NativeCandidateLeaseError> {
    let id = |column| -> Result<Uuid, NativeCandidateLeaseError> {
        let raw: String = row.try_get("", column)?;
        Uuid::parse_str(&raw)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or(NativeCandidateLeaseError::InvalidLease)
    };
    let lease = NativeCandidateLease {
        build_id: id("build_id")?,
        request_id: id("request_id")?,
        worker_id: id("worker_id")?,
        lease_id: id("lease_id")?,
        issued_at_ms: row.try_get("", "issued_at_ms")?,
        expires_at_ms: row.try_get("", "expires_at_ms")?,
    };
    if lease.issued_at_ms <= 0
        || lease.issued_at_ms.checked_add(LEASE_MILLIS) != Some(lease.expires_at_ms)
    {
        return Err(NativeCandidateLeaseError::InvalidLease);
    }
    Ok(lease)
}
