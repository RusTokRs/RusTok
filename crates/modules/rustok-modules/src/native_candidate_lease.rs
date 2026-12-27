//! Native candidate lease issuance and renewal. These records are not a build receipt or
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

/// Serializable worker-only build description derived from an owner claim.
/// It contains no platform actor, DB handle, registry credential or signing
/// permit. A remote consumer must still hash and validate materialized inputs;
/// the owner never accepts this DTO as proof of a fresh claim or policy.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeCandidateWorkDescriptor {
    pub lease: NativeCandidateLease,
    pub binding: rustok_build::NativeCandidateOverlayBinding,
    pub overlay_digest: String,
    pub manifest_toml: String,
    pub execution_plan: rustok_build::BuildExecutionPlan,
}

impl NativeCandidateWork {
    pub fn descriptor(&self) -> Result<NativeCandidateWorkDescriptor, NativeCandidateLeaseError> {
        let input = self.source.release_input();
        let result = NativeCandidateWorkDescriptor {
            lease: self.lease.clone(),
            binding: self.source.admission().binding.clone(),
            overlay_digest: self.source.admission().overlay_digest.clone(),
            manifest_toml: String::from_utf8(input.manifest_bytes().to_vec())
                .map_err(|_| NativeCandidateLeaseError::InputChanged)?,
            execution_plan: input.execution_plan().clone(),
        };
        result.validate()?;
        Ok(result)
    }
}

impl NativeCandidateWorkDescriptor {
    pub fn validate(&self) -> Result<(), NativeCandidateLeaseError> {
        let lease = &self.lease;
        let binding = &self.binding;
        let candidate = &binding.candidate;
        let bare_hash = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if lease.build_id.is_nil()
            || lease.request_id.is_nil()
            || lease.worker_id.is_nil()
            || lease.lease_id.is_nil()
            || lease.expires_at_ms <= lease.issued_at_ms
            || lease.build_id != binding.build_id
            || candidate.base_revision <= 0
            || ![
                &candidate.base_manifest_hash,
                &candidate.target_manifest_hash,
                &binding.request_hash,
                &binding.manifest_sha256,
            ]
            .iter()
            .all(|value| bare_hash(value))
            || !crate::trust::is_sha256_digest(&binding.platform_source_digest)
            || !crate::trust::is_sha256_digest(&self.overlay_digest)
            || self.manifest_toml.is_empty()
            || self.manifest_toml.len() > 2 * 1024 * 1024
            || crate::trust::sha256_digest(self.manifest_toml.as_bytes())
                != format!("sha256:{}", binding.manifest_sha256)
        {
            return Err(NativeCandidateLeaseError::InputChanged);
        }
        let target = self
            .execution_plan
            .cargo_target
            .as_deref()
            .ok_or(NativeCandidateLeaseError::InputChanged)?;
        crate::native_server_build_cargo_args(&self.execution_plan, target)
            .map_err(|_| NativeCandidateLeaseError::InputChanged)?;
        Ok(())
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
        ensure_lease_live(&transaction, backend, &lease).await?;
        transaction.commit().await?;
        Ok(NativeCandidateWork {
            lease,
            source: current,
        })
    }

    /// Extend the latest live lease for the same authenticated worker.
    /// The observed deadline acts as an idempotency key and prevents stale
    /// retries from extending the lease a second time.
    pub async fn renew(
        &self,
        request: NativeCandidateLeaseRequest,
        lease_id: Uuid,
        previous_expires_at_ms: i64,
    ) -> Result<NativeCandidateLease, NativeCandidateLeaseError> {
        if request.build_id.is_nil()
            || request.request_id.is_nil()
            || lease_id.is_nil()
            || previous_expires_at_ms <= 0
        {
            return Err(NativeCandidateLeaseError::InvalidRequest);
        }

        let (transaction, worker_id) = self.authorize(&request).await?;
        read_bound_source(&transaction, request.build_id, true).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(sea_orm::DbErr::from)?;
        let now_ms = database_time_ms(&transaction, backend).await?;
        let mut lease = current_lease(&transaction, backend, request.build_id)
            .await?
            .filter(|lease| lease.lease_id == lease_id)
            .ok_or(NativeCandidateLeaseError::Expired)?;
        if lease.request_id != request.request_id || lease.worker_id != worker_id {
            return Err(NativeCandidateLeaseError::RequestConflict);
        }
        if !(lease.issued_at_ms..lease.expires_at_ms).contains(&now_ms) {
            return Err(NativeCandidateLeaseError::Expired);
        }

        if previous_expires_at_ms != lease.expires_at_ms {
            let replay = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT 1 FROM module_native_candidate_lease_renewals
                         WHERE lease_id = {} AND previous_expires_at_ms = {}",
                        backend.placeholder(1),
                        backend.placeholder(2),
                    ),
                    [lease_id.to_string().into(), previous_expires_at_ms.into()],
                ))
                .await?;
            if replay.is_none() {
                return Err(NativeCandidateLeaseError::RequestConflict);
            }
        } else {
            let expires_at_ms = now_ms
                .checked_add(LEASE_MILLIS)
                .ok_or(NativeCandidateLeaseError::InvalidLease)?;
            // An immediate heartbeat or a backwards clock jump must not
            // shorten the current deadline.
            if expires_at_ms > lease.expires_at_ms {
                let args = (1..=4)
                    .map(|param| backend.placeholder(param))
                    .collect::<Vec<_>>()
                    .join(", ");
                transaction
                    .execute_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!(
                            "INSERT INTO module_native_candidate_lease_renewals
                             (lease_id, previous_expires_at_ms, renewed_at_ms, expires_at_ms)
                             VALUES ({args})"
                        ),
                        [
                            lease_id.to_string().into(),
                            previous_expires_at_ms.into(),
                            now_ms.into(),
                            expires_at_ms.into(),
                        ],
                    ))
                    .await?;
                lease.expires_at_ms = expires_at_ms;
            }
        }
        ensure_lease_live(&transaction, backend, &lease).await?;
        transaction.commit().await?;
        Ok(lease)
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

pub(crate) async fn database_time_ms(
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

// Both first issuance and observational replays must still be live after
// any storage work, while the per-build intake and serving fences are held.
pub(crate) async fn ensure_lease_live(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    lease: &NativeCandidateLease,
) -> Result<(), NativeCandidateLeaseError> {
    let now = database_time_ms(transaction, backend).await?;
    if !(lease.issued_at_ms..lease.expires_at_ms).contains(&now) {
        return Err(NativeCandidateLeaseError::Expired);
    }
    Ok(())
}

// The serving row, admitted parent, and durable build are already fenced.
async fn issue_lease(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    request: NativeCandidateLeaseRequest,
    worker_id: Uuid,
    now_ms: i64,
) -> Result<NativeCandidateLease, NativeCandidateLeaseError> {
    let latest = current_lease(transaction, backend, request.build_id).await?;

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
        return latest
            .filter(|latest| {
                latest.lease_id == lease.lease_id
                    && (latest.issued_at_ms..latest.expires_at_ms).contains(&now_ms)
            })
            .ok_or(NativeCandidateLeaseError::Expired);
    }

    if latest.is_some_and(|lease| lease.expires_at_ms > now_ms) {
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

pub(crate) async fn current_lease(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    build_id: Uuid,
) -> Result<Option<NativeCandidateLease>, NativeCandidateLeaseError> {
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT l.lease_id, l.request_id, l.build_id, l.worker_id, l.issued_at_ms,
                        l.expires_at_ms,
                        COALESCE((SELECT MAX(r.expires_at_ms)
                            FROM module_native_candidate_lease_renewals r
                            WHERE r.lease_id = l.lease_id), l.expires_at_ms) AS effective_expiry
                 FROM module_native_candidate_build_leases l WHERE l.build_id = {}
                 ORDER BY l.expires_at_ms DESC LIMIT 1",
                backend.placeholder(1)
            ),
            [build_id.to_string().into()],
        ))
        .await?;
    row.map(|row| {
        let mut lease = decode_lease(&row)?;
        let effective_expiry: i64 = row.try_get("", "effective_expiry")?;
        if effective_expiry < lease.expires_at_ms {
            return Err(NativeCandidateLeaseError::InvalidLease);
        }
        lease.expires_at_ms = effective_expiry;
        Ok(lease)
    })
    .transpose()
}

/// Read the original build lease identity from immutable history. An
/// independent deployment approval must not depend on the worker retaining
/// the current lease or renewing it after signed admission settled.
pub(crate) async fn recorded_lease(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    lease_id: Uuid,
) -> Result<Option<NativeCandidateLease>, NativeCandidateLeaseError> {
    let row = transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT lease_id, request_id, build_id, worker_id, issued_at_ms, expires_at_ms FROM module_native_candidate_build_leases WHERE lease_id={}", backend.placeholder(1)),
        [lease_id.to_string().into()],
    )).await?;
    row.as_ref().map(decode_lease).transpose()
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
