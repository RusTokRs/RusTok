//! Durable owner-owned delivery state for artifact Schedule bindings.
//!
//! A clock/materializer computes due slots and calls `enqueue`; this module
//! owns the immutable slot queue and adapts it to the platform scheduler. It
//! never creates a module-local timer or executes a mutable catalog release.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseConnection, QueryResult, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use rustok_api::{
    HostRuntimeContext, ModuleWorkError, ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome,
    ModuleWorkSource,
};
use rustok_runtime::{ModuleWorkRegistration, ModuleWorkScheduler};
use rustok_sandbox::ExecutionPhase;

use crate::backend::SupportedBackend;
use crate::{
    ArtifactBindingDispatch, ArtifactInstallationTarget, ArtifactReleaseRef,
    ArtifactScheduleMaterializationConfig, ArtifactScheduleMaterializer,
    ControlPlaneInfrastructure, ModuleArtifactDescriptor, ModuleRuntimeBinding,
    ModuleRuntimeBindingKind, SharedArtifactBindingExecutor, SharedArtifactDeliveryTenantSource,
    data::{configure_tenant_scope, uuid_from_row},
    schedule_binding_digest,
};

const MAX_BINDING_ID_BYTES: usize = 128;
const MAX_WORKER_ID_BYTES: usize = 128;
const MAX_ERROR_CODE_BYTES: usize = 96;
/// Upper bound on poison/lost-race candidates one `claim_next` call will
/// skip before reporting no work, so a single poll stays time-bounded.
const MAX_CANDIDATE_SKIPS_PER_CLAIM: usize = 16;

/// Stable generic-scheduler identity for all artifact Schedule slot work.
pub const ARTIFACT_SCHEDULE_DELIVERY_WORKER: &str = "artifact_schedule_delivery";

/// One immutable UTC slot supplied by the owner clock/materializer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactScheduleDeliveryRequest {
    pub tenant_id: Uuid,
    pub installation_id: Uuid,
    pub binding_id: String,
    pub scheduled_for: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactScheduleDeliveryReceipt {
    pub delivery_id: Uuid,
    pub created: bool,
}

/// The persisted descriptor is revalidated after claim. This item never
/// contains a catalog identity or a mutable effective-release lookup.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ArtifactScheduleDeliveryWorkItem {
    pub delivery_id: Uuid,
    pub tenant_id: Uuid,
    pub installation_id: Uuid,
    pub attempt: u32,
    pub claim_token: Uuid,
    pub scheduled_for: DateTime<Utc>,
    pub schedule_digest: String,
    pub release: ArtifactReleaseRef,
    pub binding: ModuleRuntimeBinding,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtifactScheduleDeliveryOutcome {
    Succeeded,
    Retryable {
        error_code: String,
    },
    /// The binding was denied by effective policy before any guest
    /// execution. The delivery is parked (returned to `pending` with its
    /// claim's attempt increment reverted) so a later re-enable can still
    /// deliver it; only genuine execution failures spend the
    /// `max_attempts` dead-letter budget.
    Held {
        error_code: String,
    },
    DeadLetter {
        error_code: String,
    },
    Cancelled {
        error_code: String,
    },
}

/// Queue-owned execution limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactScheduleDeliveryConfig {
    pub max_attempts: u32,
    pub lease_seconds: u32,
    pub retry_base_seconds: u32,
    pub retry_max_seconds: u32,
}

impl Default for ArtifactScheduleDeliveryConfig {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            lease_seconds: 60,
            retry_base_seconds: 5,
            retry_max_seconds: 300,
        }
    }
}

impl ArtifactScheduleDeliveryConfig {
    fn validate(&self) -> Result<(), ArtifactScheduleDeliveryError> {
        if self.max_attempts == 0
            || self.max_attempts > 100
            || self.lease_seconds == 0
            || self.lease_seconds > 3_600
            || self.retry_base_seconds == 0
            || self.retry_max_seconds < self.retry_base_seconds
            || self.retry_max_seconds > 86_400
        {
            return Err(ArtifactScheduleDeliveryError::InvalidConfiguration);
        }
        Ok(())
    }

    fn retry_delay_seconds(&self, attempt: u32) -> u32 {
        self.retry_base_seconds
            .saturating_mul(2_u32.pow(attempt.saturating_sub(1).min(16)))
            .min(self.retry_max_seconds)
    }
}

#[derive(Clone)]
pub struct SeaOrmArtifactScheduleDeliveryQueue {
    db: DatabaseConnection,
    config: ArtifactScheduleDeliveryConfig,
    infrastructure: ControlPlaneInfrastructure,
}

impl SeaOrmArtifactScheduleDeliveryQueue {
    pub fn new(
        db: DatabaseConnection,
        config: ArtifactScheduleDeliveryConfig,
    ) -> Result<Self, ArtifactScheduleDeliveryError> {
        Self::with_infrastructure(db, config, ControlPlaneInfrastructure::default())
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        config: ArtifactScheduleDeliveryConfig,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Result<Self, ArtifactScheduleDeliveryError> {
        config.validate()?;
        Ok(Self {
            db,
            config,
            infrastructure,
        })
    }

    pub fn config(&self) -> &ArtifactScheduleDeliveryConfig {
        &self.config
    }

    /// Creates one idempotent slot record. The queue derives and stores the
    /// Schedule binding digest in the same tenant-scoped transaction.
    pub async fn enqueue(
        &self,
        request: ArtifactScheduleDeliveryRequest,
    ) -> Result<ArtifactScheduleDeliveryReceipt, ArtifactScheduleDeliveryError> {
        validate_request(&request)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, request.tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        let receipt = self
            .enqueue_in_transaction(&transaction, backend, request)
            .await?;
        transaction.commit().await.map_err(storage_error)?;
        Ok(receipt)
    }

    /// Transaction-scoped core of [`Self::enqueue`]. The caller owns the
    /// transaction, its tenant scope, and the commit; the schedule
    /// materializer uses this so cursor locking, the overlap probe, slot
    /// creation, and the cursor advance commit atomically (one
    /// transaction per binding, no check-then-enqueue window).
    pub(crate) async fn enqueue_in_transaction(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        backend: SupportedBackend,
        request: ArtifactScheduleDeliveryRequest,
    ) -> Result<ArtifactScheduleDeliveryReceipt, ArtifactScheduleDeliveryError> {
        validate_request(&request)?;
        let descriptor = load_admitted_descriptor(
            transaction,
            backend,
            request.tenant_id,
            request.installation_id,
        )
        .await?;
        let schedule_digest = schedule_digest_for_binding(&descriptor, &request.binding_id)?;
        let delivery_id = self.infrastructure.new_id();
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_schedule_deliveries \
                     (delivery_id, tenant_id, installation_id, binding_id, schedule_digest, scheduled_for, \
                      attempt, status, available_at, created_at) \
                     VALUES ({}, {}, {}, {}, {}, {}, 0, 'pending', {}, {}) \
                     ON CONFLICT (tenant_id, installation_id, binding_id, scheduled_for) DO NOTHING",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    backend.placeholder(7),
                    backend.now_sql(),
                ),
                vec![
                    backend.uuid_value(delivery_id),
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(request.installation_id),
                    request.binding_id.clone().into(),
                    schedule_digest.clone().into(),
                    backend.datetime_value(request.scheduled_for),
                    // A slot becomes claimable at its scheduled instant, not
                    // at enqueue time: available_at gates claiming, so it
                    // must start at scheduled_for even when a caller
                    // enqueues ahead of the slot.
                    backend.datetime_value(request.scheduled_for),
                ],
            ))
            .await
            .map_err(storage_error)?;
        if inserted.rows_affected() == 1 {
            return Ok(ArtifactScheduleDeliveryReceipt {
                delivery_id,
                created: true,
            });
        }

        let existing = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT delivery_id, schedule_digest FROM module_artifact_schedule_deliveries \
                     WHERE tenant_id = {} AND installation_id = {} AND binding_id = {} \
                       AND scheduled_for = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    backend.uuid_value(request.tenant_id),
                    backend.uuid_value(request.installation_id),
                    request.binding_id.into(),
                    backend.datetime_value(request.scheduled_for),
                ],
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                ArtifactScheduleDeliveryError::Storage("slot conflict was not readable".to_string())
            })?;
        let existing_digest: String = existing
            .try_get("", "schedule_digest")
            .map_err(storage_error)?;
        if existing_digest != schedule_digest {
            return Err(ArtifactScheduleDeliveryError::ScheduleChanged);
        }
        let delivery_id =
            uuid_from_row(&existing, "delivery_id", backend).map_err(storage_error)?;
        Ok(ArtifactScheduleDeliveryReceipt {
            delivery_id,
            created: false,
        })
    }

    /// Reclaims abandoned leases then claims one due slot for one tenant. A
    /// disabled, uninstalled, or changed slot is cancelled before dispatch.
    pub async fn claim_next(
        &self,
        tenant_id: Uuid,
        worker_id: &str,
    ) -> Result<Option<ArtifactScheduleDeliveryWorkItem>, ArtifactScheduleDeliveryError> {
        validate_worker_id(worker_id)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        crate::delivery_lease::expire_claims(
            &transaction,
            backend,
            crate::delivery_lease::DeliveryQueue::Schedule,
            tenant_id,
            self.config.max_attempts,
            self.config.retry_base_seconds,
            self.config.retry_max_seconds,
        )
        .await
        .map_err(storage_error)?;
        let lock = if backend == SupportedBackend::Postgres {
            " FOR UPDATE SKIP LOCKED"
        } else {
            ""
        };
        // A poison candidate (uninstalled, quarantined, binding or
        // digest gone) is cancelled and the scan moves on within the
        // same claim call, bounded so one poll cannot spin forever on a
        // poisoned backlog. (Previously each poison item ended the
        // claim with `Ok(None)`, draining one item per poll and
        // starving the valid work queued behind it.)
        for _skip in 0..MAX_CANDIDATE_SKIPS_PER_CLAIM {
            let candidate = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT delivery_id, installation_id, binding_id, schedule_digest, scheduled_for \
                         FROM module_artifact_schedule_deliveries \
                         WHERE tenant_id = {} AND status = 'pending' AND available_at <= {} \
                         ORDER BY available_at, delivery_id LIMIT 1{lock}",
                        backend.placeholder(1),
                        backend.now_sql(),
                    ),
                    vec![backend.uuid_value(tenant_id)],
                ))
                .await
                .map_err(storage_error)?;
            let Some(candidate) = candidate else {
                transaction.commit().await.map_err(storage_error)?;
                return Ok(None);
            };
            let delivery_id =
                uuid_from_row(&candidate, "delivery_id", backend).map_err(storage_error)?;
            let installation_id =
                uuid_from_row(&candidate, "installation_id", backend).map_err(storage_error)?;
            let binding_id: String = candidate.try_get("", "binding_id").map_err(storage_error)?;
            let persisted_digest: String = candidate
                .try_get("", "schedule_digest")
                .map_err(storage_error)?;
            let scheduled_for = datetime_from_row(&candidate, "scheduled_for", backend)?;
            let descriptor = match load_admitted_descriptor(
                &transaction,
                backend,
                tenant_id,
                installation_id,
            )
            .await
            {
                Ok(descriptor) => descriptor,
                Err(ArtifactScheduleDeliveryError::InstallationUnavailable) => {
                    cancel_unavailable(&transaction, backend, tenant_id, delivery_id).await?;
                    continue;
                }
                Err(error) => {
                    transaction.rollback().await.map_err(|rollback_error| {
                            storage_error(format!(
                                "{error}; additionally, rolling back the schedule claim failed: {rollback_error}"
                            ))
                        })?;
                    return Err(error);
                }
            };
            let schedule_digest = match schedule_digest_for_binding(&descriptor, &binding_id) {
                Ok(digest) => digest,
                Err(ArtifactScheduleDeliveryError::BindingUnavailable) => {
                    cancel_unavailable(&transaction, backend, tenant_id, delivery_id).await?;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if schedule_digest != persisted_digest {
                cancel_unavailable(&transaction, backend, tenant_id, delivery_id).await?;
                continue;
            }
            // This fence is independent of both the attempt budget and any
            // injected deterministic ID source used for durable entity IDs.
            let claim_token = Uuid::new_v4();
            let claimed = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "UPDATE module_artifact_schedule_deliveries \
                         SET status = 'running', attempt = attempt + 1, claimed_by = {}, \
                             claimed_until = {}, claim_token = {}, last_error_code = NULL \
                         WHERE delivery_id = {} AND tenant_id = {} AND status = 'pending' \
                           AND available_at <= {}",
                        backend.placeholder(1),
                        lease_expression(backend, 2),
                        backend.placeholder(5),
                        backend.placeholder(3),
                        backend.placeholder(4),
                        backend.now_sql(),
                    ),
                    vec![
                        worker_id.to_owned().into(),
                        i64::from(self.config.lease_seconds).into(),
                        backend.uuid_value(delivery_id),
                        backend.uuid_value(tenant_id),
                        backend.uuid_value(claim_token),
                    ],
                ))
                .await
                .map_err(storage_error)?;
            if claimed.rows_affected() != 1 {
                // Lost the claim race for this candidate; try the next one.
                continue;
            }
            let attempt = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT attempt FROM module_artifact_schedule_deliveries \
                         WHERE delivery_id = {} AND tenant_id = {} AND status = 'running' AND claimed_by = {}",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3),
                    ),
                    vec![
                        backend.uuid_value(delivery_id),
                        backend.uuid_value(tenant_id),
                        worker_id.to_owned().into(),
                    ],
                ))
                .await
                .map_err(storage_error)?
                .ok_or(ArtifactScheduleDeliveryError::ClaimLost)
                .and_then(|row| attempt_from_row(&row, backend))?;
            let release = descriptor.release_ref();
            let binding = descriptor
                .bindings
                .into_iter()
                .find(|binding| {
                    binding.id == binding_id && binding.kind == ModuleRuntimeBindingKind::Schedule
                })
                .ok_or(ArtifactScheduleDeliveryError::BindingUnavailable)?;
            if !crate::delivery_lease::record_retry_authority(
                &transaction,
                backend,
                crate::delivery_lease::DeliveryQueue::Schedule,
                tenant_id,
                delivery_id,
                claim_token,
                binding.idempotency,
            )
            .await
            .map_err(storage_error)?
            {
                return Err(ArtifactScheduleDeliveryError::ClaimLost);
            }
            transaction.commit().await.map_err(storage_error)?;
            return Ok(Some(ArtifactScheduleDeliveryWorkItem {
                delivery_id,
                tenant_id,
                installation_id,
                attempt,
                claim_token,
                scheduled_for,
                schedule_digest,
                release,
                binding,
            }));
        }
        transaction.commit().await.map_err(storage_error)?;
        Ok(None)
    }

    pub async fn complete(
        &self,
        tenant_id: Uuid,
        worker_id: &str,
        delivery_id: Uuid,
        attempt: u32,
        claim_token: Uuid,
        outcome: ArtifactScheduleDeliveryOutcome,
    ) -> Result<(), ArtifactScheduleDeliveryError> {
        validate_worker_id(worker_id)?;
        if delivery_id.is_nil() || claim_token.is_nil() || attempt == 0 {
            return Err(ArtifactScheduleDeliveryError::InvalidCompletion);
        }
        let (status, error_code, terminal_column, retryable, held) = match outcome {
            ArtifactScheduleDeliveryOutcome::Succeeded => {
                ("succeeded", None, Some("completed_at"), false, false)
            }
            ArtifactScheduleDeliveryOutcome::Cancelled { error_code } => {
                validate_error_code(&error_code)?;
                (
                    "cancelled",
                    Some(error_code),
                    Some("cancelled_at"),
                    false,
                    false,
                )
            }
            ArtifactScheduleDeliveryOutcome::DeadLetter { error_code } => {
                validate_error_code(&error_code)?;
                (
                    "dead_letter",
                    Some(error_code),
                    Some("dead_lettered_at"),
                    false,
                    false,
                )
            }
            ArtifactScheduleDeliveryOutcome::Retryable { error_code } => {
                validate_error_code(&error_code)?;
                ("pending", Some(error_code), None, true, false)
            }
            ArtifactScheduleDeliveryOutcome::Held { error_code } => {
                validate_error_code(&error_code)?;
                ("pending", Some(error_code), None, false, true)
            }
        };
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(storage_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(storage_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(storage_error)?;
        if !crate::delivery_lease::lock_for_completion(
            &transaction,
            backend,
            crate::delivery_lease::DeliveryQueue::Schedule,
            tenant_id,
            delivery_id,
        )
        .await
        .map_err(storage_error)?
        {
            return Err(ArtifactScheduleDeliveryError::ClaimLost);
        }
        let affected = if held {
            complete_held(
                &transaction,
                ScheduleDeliveryClaim {
                    backend,
                    tenant_id,
                    worker_id,
                    delivery_id,
                    attempt,
                    claim_token,
                },
                // INVARIANT: held outcome branch guarantees error_code is Some
                error_code
                    .as_deref()
                    .expect("held outcome has an error code"),
                self.config.retry_delay_seconds(attempt),
            )
            .await?
        } else if retryable && attempt < self.config.max_attempts {
            complete_retryable(
                &transaction,
                ScheduleDeliveryClaim {
                    backend,
                    tenant_id,
                    worker_id,
                    delivery_id,
                    attempt,
                    claim_token,
                },
                // INVARIANT: retryable outcome branch guarantees error_code is Some
                error_code
                    .as_deref()
                    .expect("retryable outcome has an error code"),
                self.config.retry_delay_seconds(attempt),
            )
            .await?
        } else {
            let status = if retryable { "dead_letter" } else { status };
            let terminal_column = if retryable {
                "dead_lettered_at"
            } else {
                // INVARIANT: non-retryable terminal outcome guarantees terminal_column is Some
                terminal_column.expect("terminal outcome has a timestamp")
            };
            complete_terminal(
                &transaction,
                ScheduleDeliveryClaim {
                    backend,
                    tenant_id,
                    worker_id,
                    delivery_id,
                    attempt,
                    claim_token,
                },
                status,
                error_code.as_deref(),
                terminal_column,
            )
            .await?
        };
        if affected != 1 {
            return Err(ArtifactScheduleDeliveryError::ClaimLost);
        }
        transaction.commit().await.map_err(storage_error)?;
        Ok(())
    }
}

/// The adapter delegates scheduling and shutdown to `ModuleWorkScheduler`; it
/// has no competing `tokio::spawn` loop or module-local timer.
#[derive(Clone)]
pub struct ArtifactScheduleDeliveryWorkAdapter {
    queue: SeaOrmArtifactScheduleDeliveryQueue,
    materializer: ArtifactScheduleMaterializer,
    executor: SharedArtifactBindingExecutor,
    tenants: SharedArtifactDeliveryTenantSource,
    worker_id: String,
    tenant_cursor: Arc<std::sync::atomic::AtomicUsize>,
}

impl ArtifactScheduleDeliveryWorkAdapter {
    pub fn new(
        queue: SeaOrmArtifactScheduleDeliveryQueue,
        executor: SharedArtifactBindingExecutor,
        tenants: SharedArtifactDeliveryTenantSource,
        worker_id: String,
    ) -> Result<Self, ArtifactScheduleDeliveryError> {
        let materializer = ArtifactScheduleMaterializer::new(
            queue.db.clone(),
            queue.clone(),
            ArtifactScheduleMaterializationConfig::default(),
        )
        .map_err(|error| ArtifactScheduleDeliveryError::Storage(error.to_string()))?;
        Self::with_materializer(queue, materializer, executor, tenants, worker_id)
    }

    pub fn with_materializer(
        queue: SeaOrmArtifactScheduleDeliveryQueue,
        materializer: ArtifactScheduleMaterializer,
        executor: SharedArtifactBindingExecutor,
        tenants: SharedArtifactDeliveryTenantSource,
        worker_id: String,
    ) -> Result<Self, ArtifactScheduleDeliveryError> {
        validate_worker_id(&worker_id)?;
        Ok(Self {
            queue,
            materializer,
            executor,
            tenants,
            worker_id,
            tenant_cursor: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    pub async fn register_with(
        self,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        let adapter = Arc::new(self);
        scheduler.register(adapter.clone(), adapter).await
    }

    fn payload(item: &ModuleWorkItem) -> Result<ArtifactScheduleDeliveryWorkItem, ModuleWorkError> {
        serde_json::from_value(item.payload.clone()).map_err(|_| {
            ModuleWorkError::Source("artifact schedule work item payload is invalid".to_string())
        })
    }
}

/// Registration requires explicit host handles and fails closed if either the
/// executor or tenant enumerator has not been composed.
#[derive(Clone, Debug)]
pub struct ArtifactScheduleDeliveryWorkRegistration {
    pub config: ArtifactScheduleDeliveryConfig,
    pub materialization: ArtifactScheduleMaterializationConfig,
    pub worker_id: String,
}

impl Default for ArtifactScheduleDeliveryWorkRegistration {
    fn default() -> Self {
        Self {
            config: ArtifactScheduleDeliveryConfig::default(),
            materialization: ArtifactScheduleMaterializationConfig::default(),
            worker_id: ARTIFACT_SCHEDULE_DELIVERY_WORKER.to_string(),
        }
    }
}

#[async_trait]
impl ModuleWorkRegistration for ArtifactScheduleDeliveryWorkRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        let executor = host
            .shared_get::<SharedArtifactBindingExecutor>()
            .ok_or_else(|| {
                ModuleWorkError::Handler("artifact schedule executor handle is missing".to_string())
            })?;
        let tenants = host
            .shared_get::<SharedArtifactDeliveryTenantSource>()
            .ok_or_else(|| {
                ModuleWorkError::Handler(
                    "artifact schedule tenant source handle is missing".to_string(),
                )
            })?;
        let queue = SeaOrmArtifactScheduleDeliveryQueue::new(host.db_clone(), self.config.clone())
            .map_err(|error| ModuleWorkError::Handler(error.to_string()))?;
        let materializer = ArtifactScheduleMaterializer::new(
            host.db_clone(),
            queue.clone(),
            self.materialization.clone(),
        )
        .map_err(|error| ModuleWorkError::Handler(error.to_string()))?;
        ArtifactScheduleDeliveryWorkAdapter::with_materializer(
            queue,
            materializer,
            executor,
            tenants,
            self.worker_id.clone(),
        )
        .map_err(|error| ModuleWorkError::Handler(error.to_string()))?
        .register_with(scheduler)
        .await
    }
}

#[async_trait]
impl ModuleWorkSource for ArtifactScheduleDeliveryWorkAdapter {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError> {
        if worker_slug != ARTIFACT_SCHEDULE_DELIVERY_WORKER {
            return Ok(None);
        }
        let mut tenant_ids = self
            .tenants
            .tenant_ids()
            .await
            .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
        if tenant_ids.iter().any(Uuid::is_nil) {
            return Err(ModuleWorkError::Source(
                "artifact schedule tenant source returned a nil tenant id".to_string(),
            ));
        }
        tenant_ids.sort_unstable();
        tenant_ids.dedup();
        if !tenant_ids.is_empty() {
            let start = self
                .tenant_cursor
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                % tenant_ids.len();
            tenant_ids.rotate_left(start);
        }
        let mut first_error = None;
        for tenant_id in tenant_ids {
            if let Err(error) = self
                .materializer
                .materialize_tenant(tenant_id, self.queue.infrastructure.now())
                .await
            {
                tracing::error!(%tenant_id, %error, "artifact schedule materialization failed");
                if first_error.is_none() {
                    first_error = Some(error.to_string());
                }
                // A failed materializer has not invalidated already durable
                // slots. Claim them through the independent admission gate.
            }
            let item = match self.queue.claim_next(tenant_id, &self.worker_id).await {
                Ok(item) => item,
                Err(error) => {
                    tracing::error!(%tenant_id, %error, "artifact schedule delivery claim failed");
                    if first_error.is_none() {
                        first_error = Some(error.to_string());
                    }
                    continue;
                }
            };
            if let Some(item) = item {
                return Ok(Some(ModuleWorkItem {
                    id: item.delivery_id,
                    tenant_id: item.tenant_id,
                    worker_slug: ARTIFACT_SCHEDULE_DELIVERY_WORKER.to_string(),
                    lease_token: item.claim_token.to_string(),
                    // INVARIANT: ScheduleDeliveryWorkItem contains only serializable fields
                    payload: serde_json::to_value(item).expect("schedule work item must serialize"),
                }));
            }
        }
        match first_error {
            Some(error) => Err(ModuleWorkError::Source(error)),
            None => Ok(None),
        }
    }

    async fn complete(
        &self,
        item: &ModuleWorkItem,
        outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError> {
        if item.worker_slug != ARTIFACT_SCHEDULE_DELIVERY_WORKER {
            return Err(ModuleWorkError::Source(
                "artifact schedule completion has the wrong worker slug".to_string(),
            ));
        }
        let payload = Self::payload(item)?;
        if payload.delivery_id != item.id
            || payload.tenant_id != item.tenant_id
            || payload.claim_token.to_string() != item.lease_token
        {
            return Err(ModuleWorkError::Source(
                "artifact schedule completion identity does not match its payload".to_string(),
            ));
        }
        let outcome = match outcome {
            ModuleWorkOutcome::Completed => ArtifactScheduleDeliveryOutcome::Succeeded,
            // A policy denial never executed the guest; park the delivery
            // instead of spending its failure-attempt budget.
            ModuleWorkOutcome::Held { message } => ArtifactScheduleDeliveryOutcome::Held {
                error_code: crate::dispatcher::delivery_error_code(
                    &message,
                    crate::dispatcher::DELIVERY_CODE_DENIED_BY_POLICY,
                ),
            },
            ModuleWorkOutcome::Retryable { message } => {
                ArtifactScheduleDeliveryOutcome::Retryable {
                    error_code: crate::dispatcher::delivery_error_code(
                        &message,
                        "execution_failed",
                    ),
                }
            }
            ModuleWorkOutcome::Rejected { message } => {
                ArtifactScheduleDeliveryOutcome::DeadLetter {
                    error_code: crate::dispatcher::delivery_error_code(
                        &message,
                        "execution_rejected",
                    ),
                }
            }
            ModuleWorkOutcome::Cancelled => ArtifactScheduleDeliveryOutcome::Cancelled {
                error_code: "execution_cancelled".to_string(),
            },
        };
        self.queue
            .complete(
                payload.tenant_id,
                &self.worker_id,
                payload.delivery_id,
                payload.attempt,
                payload.claim_token,
                outcome,
            )
            .await
            .map_err(|error| ModuleWorkError::Source(error.to_string()))
    }
}

#[async_trait]
impl ModuleWorkHandler for ArtifactScheduleDeliveryWorkAdapter {
    fn worker_slug(&self) -> &'static str {
        ARTIFACT_SCHEDULE_DELIVERY_WORKER
    }

    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        if item.worker_slug != ARTIFACT_SCHEDULE_DELIVERY_WORKER {
            return Err(ModuleWorkError::Handler(
                "artifact schedule execution has the wrong worker slug".to_string(),
            ));
        }
        let payload = Self::payload(&item)?;
        if payload.delivery_id != item.id
            || payload.tenant_id != item.tenant_id
            || payload.claim_token.to_string() != item.lease_token
        {
            return Err(ModuleWorkError::Handler(
                "artifact schedule execution identity does not match its payload".to_string(),
            ));
        }
        if !crate::delivery_lease::is_live(
            &self.queue.db,
            crate::delivery_lease::DeliveryQueue::Schedule,
            payload.tenant_id,
            payload.delivery_id,
            &self.worker_id,
            payload.claim_token,
            payload.attempt,
        )
        .await
        .map_err(|error| ModuleWorkError::Handler(error.to_string()))?
        {
            return Err(ModuleWorkError::Handler(
                "artifact schedule execution claim is no longer live".to_string(),
            ));
        }
        match self
            .executor
            .dispatch_binding(ArtifactBindingDispatch {
                release: &payload.release,
                binding: &payload.binding,
                target: ArtifactInstallationTarget::ExactInstallation {
                    installation_id: payload.installation_id,
                },
                tenant_id: payload.tenant_id,
                admission: crate::ArtifactExecutionAdmission::owner_revalidation(
                    payload.tenant_id,
                    &payload.release,
                    ArtifactInstallationTarget::ExactInstallation {
                        installation_id: payload.installation_id,
                    },
                ),
                input: serde_json::json!({
                    "binding_id": payload.binding.id.clone(),
                    "scheduled_for": payload.scheduled_for,
                    "schedule_digest": payload.schedule_digest.clone(),
                }),
                phase: ExecutionPhase::Scheduled,
                context: crate::ArtifactBindingExecutionContext {
                    actor_id: None,
                    trace_id: Some(format!("artifact-schedule:{}", payload.delivery_id)),
                    idempotency_key: Some(payload.delivery_id),
                },
            })
            .await
        {
            Ok(_) => Ok(ModuleWorkOutcome::Completed),
            Err(error) if error.is_policy_denied() => Ok(ModuleWorkOutcome::Held {
                message: error.code().to_string(),
            }),
            Err(error) if error.is_terminal_for(payload.binding.idempotency) => {
                Ok(ModuleWorkOutcome::Rejected {
                    message: error.code().to_string(),
                })
            }
            Err(error) => Ok(ModuleWorkOutcome::Retryable {
                message: error.code().to_string(),
            }),
        }
    }
}

fn validate_request(
    request: &ArtifactScheduleDeliveryRequest,
) -> Result<(), ArtifactScheduleDeliveryError> {
    if request.tenant_id.is_nil()
        || request.installation_id.is_nil()
        || request.binding_id.is_empty()
        || request.binding_id.len() > MAX_BINDING_ID_BYTES
        || request.scheduled_for.timestamp_subsec_nanos() != 0
    {
        return Err(ArtifactScheduleDeliveryError::InvalidRequest);
    }
    Ok(())
}

fn validate_worker_id(worker_id: &str) -> Result<(), ArtifactScheduleDeliveryError> {
    if worker_id.is_empty() || worker_id.len() > MAX_WORKER_ID_BYTES {
        return Err(ArtifactScheduleDeliveryError::InvalidWorker);
    }
    Ok(())
}

fn validate_error_code(error_code: &str) -> Result<(), ArtifactScheduleDeliveryError> {
    if error_code.is_empty()
        || error_code.len() > MAX_ERROR_CODE_BYTES
        || !error_code.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
        })
    {
        return Err(ArtifactScheduleDeliveryError::InvalidCompletion);
    }
    Ok(())
}

fn schedule_digest_for_binding(
    descriptor: &ModuleArtifactDescriptor,
    binding_id: &str,
) -> Result<String, ArtifactScheduleDeliveryError> {
    descriptor
        .bindings
        .iter()
        .find(|binding| {
            binding.id == binding_id && binding.kind == ModuleRuntimeBindingKind::Schedule
        })
        .and_then(|binding| binding.schedule.as_ref())
        .map(schedule_binding_digest)
        .ok_or(ArtifactScheduleDeliveryError::BindingUnavailable)
}

async fn load_admitted_descriptor<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    tenant_id: Uuid,
    installation_id: Uuid,
) -> Result<ModuleArtifactDescriptor, ArtifactScheduleDeliveryError> {
    // Single canonical implementation shared with the event queue; see
    // `delivery_descriptor` for the admissibility contract.
    crate::delivery_descriptor::load_admitted_descriptor(
        connection,
        backend,
        tenant_id,
        installation_id,
    )
    .await
    .map_err(|error| match error {
        crate::delivery_descriptor::LoadAdmittedDescriptorError::Unavailable
        | crate::delivery_descriptor::LoadAdmittedDescriptorError::SecurityBlocked => {
            ArtifactScheduleDeliveryError::InstallationUnavailable
        }
        crate::delivery_descriptor::LoadAdmittedDescriptorError::InvalidIdentity => {
            ArtifactScheduleDeliveryError::InvalidInstallationIdentity
        }
        crate::delivery_descriptor::LoadAdmittedDescriptorError::Storage(message) => {
            ArtifactScheduleDeliveryError::Storage(message)
        }
    })
}

async fn cancel_unavailable<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    tenant_id: Uuid,
    delivery_id: Uuid,
) -> Result<(), ArtifactScheduleDeliveryError> {
    connection.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "UPDATE module_artifact_schedule_deliveries \
         SET status = 'cancelled', claimed_by = NULL, claimed_until = NULL, last_error_code = 'schedule_unavailable', cancelled_at = {} \
         WHERE delivery_id = {} AND tenant_id = {} AND status = 'pending'",
        backend.now_sql(), backend.placeholder(1), backend.placeholder(2)),
        vec![backend.uuid_value(delivery_id), backend.uuid_value(tenant_id)])).await.map_err(storage_error)?;
    Ok(())
}

struct ScheduleDeliveryClaim<'a> {
    backend: SupportedBackend,
    tenant_id: Uuid,
    worker_id: &'a str,
    delivery_id: Uuid,
    attempt: u32,
    claim_token: Uuid,
}

async fn complete_terminal<C: ConnectionTrait>(
    connection: &C,
    claim: ScheduleDeliveryClaim<'_>,
    status: &str,
    error_code: Option<&str>,
    timestamp_column: &str,
) -> Result<u64, ArtifactScheduleDeliveryError> {
    let ScheduleDeliveryClaim {
        backend,
        tenant_id,
        worker_id,
        delivery_id,
        attempt,
        claim_token,
    } = claim;
    let (error_assignment, values) = match error_code {
        Some(error_code) => (
            format!("last_error_code = {}, ", backend.placeholder(1)),
            vec![error_code.to_owned().into()],
        ),
        None => ("last_error_code = NULL, ".to_string(), Vec::new()),
    };
    let offset = values.len();
    let result = connection.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "UPDATE module_artifact_schedule_deliveries \
         SET status = '{status}', claimed_by = NULL, claimed_until = NULL, {error_assignment}{timestamp_column} = {} \
         WHERE delivery_id = {} AND tenant_id = {} AND status = 'running' AND claimed_by = {} AND attempt = {} AND claim_token = {} AND claimed_until > {}",
        backend.now_sql(), backend.placeholder(offset + 1), backend.placeholder(offset + 2), backend.placeholder(offset + 3), backend.placeholder(offset + 4), backend.placeholder(offset + 5), backend.lease_now_sql()), {
        let mut values = values;
        values.extend([backend.uuid_value(delivery_id), backend.uuid_value(tenant_id), worker_id.to_owned().into(), i64::from(attempt).into(), backend.uuid_value(claim_token)]);
        values
    })).await.map_err(storage_error)?;
    Ok(result.rows_affected())
}

async fn complete_retryable<C: ConnectionTrait>(
    connection: &C,
    claim: ScheduleDeliveryClaim<'_>,
    error_code: &str,
    delay_seconds: u32,
) -> Result<u64, ArtifactScheduleDeliveryError> {
    let ScheduleDeliveryClaim {
        backend,
        tenant_id,
        worker_id,
        delivery_id,
        attempt,
        claim_token,
    } = claim;
    let result = connection.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "UPDATE module_artifact_schedule_deliveries \
         SET status = 'pending', claimed_by = NULL, claimed_until = NULL, last_error_code = {}, available_at = {} \
         WHERE delivery_id = {} AND tenant_id = {} AND status = 'running' AND claimed_by = {} AND attempt = {} AND claim_token = {} AND claimed_until > {}",
        backend.placeholder(1), lease_expression(backend, 2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7), backend.lease_now_sql()),
        vec![error_code.to_owned().into(), i64::from(delay_seconds).into(), backend.uuid_value(delivery_id), backend.uuid_value(tenant_id), worker_id.to_owned().into(), i64::from(attempt).into(), backend.uuid_value(claim_token)])).await.map_err(storage_error)?;
    Ok(result.rows_affected())
}

/// Parks a policy-denied delivery: identical requeue to a retryable
/// failure except the claim's attempt increment is reverted, because the
/// guest never executed. `attempt` in the guard is the claimed attempt
/// (>= 1, validated by `complete`), so the decrement cannot underflow.
async fn complete_held<C: ConnectionTrait>(
    connection: &C,
    claim: ScheduleDeliveryClaim<'_>,
    error_code: &str,
    delay_seconds: u32,
) -> Result<u64, ArtifactScheduleDeliveryError> {
    let ScheduleDeliveryClaim {
        backend,
        tenant_id,
        worker_id,
        delivery_id,
        attempt,
        claim_token,
    } = claim;
    let result = connection.execute_raw(Statement::from_sql_and_values(backend.db_backend(), format!(
        "UPDATE module_artifact_schedule_deliveries \
         SET status = 'pending', attempt = attempt - 1, claimed_by = NULL, claimed_until = NULL, last_error_code = {}, available_at = {} \
         WHERE delivery_id = {} AND tenant_id = {} AND status = 'running' AND claimed_by = {} AND attempt = {} AND claim_token = {} AND claimed_until > {}",
        backend.placeholder(1), lease_expression(backend, 2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7), backend.lease_now_sql()),
        vec![error_code.to_owned().into(), i64::from(delay_seconds).into(), backend.uuid_value(delivery_id), backend.uuid_value(tenant_id), worker_id.to_owned().into(), i64::from(attempt).into(), backend.uuid_value(claim_token)])).await.map_err(storage_error)?;
    Ok(result.rows_affected())
}

fn attempt_from_row(
    row: &QueryResult,
    backend: SupportedBackend,
) -> Result<u32, ArtifactScheduleDeliveryError> {
    let attempt = match backend {
        SupportedBackend::Postgres => {
            i64::from(row.try_get::<i32>("", "attempt").map_err(storage_error)?)
        }
        SupportedBackend::Sqlite => row.try_get::<i64>("", "attempt").map_err(storage_error)?,
    };
    u32::try_from(attempt).map_err(|_| ArtifactScheduleDeliveryError::ClaimLost)
}

fn datetime_from_row(
    row: &QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<DateTime<Utc>, ArtifactScheduleDeliveryError> {
    match backend {
        SupportedBackend::Postgres => row
            .try_get::<DateTime<Utc>>("", column)
            .map_err(storage_error),
        SupportedBackend::Sqlite => row
            .try_get::<String>("", column)
            .map_err(storage_error)
            .and_then(|value| crate::backend::parse_sqlite_datetime(&value).map_err(storage_error)),
    }
}

fn lease_expression(backend: SupportedBackend, parameter: usize) -> String {
    match backend {
        SupportedBackend::Postgres => format!(
            "clock_timestamp() + ({} * INTERVAL '1 second')",
            backend.placeholder(parameter)
        ),
        SupportedBackend::Sqlite => format!(
            "strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '+' || {} || ' seconds')",
            backend.placeholder(parameter)
        ),
    }
}

fn storage_error(error: impl std::fmt::Display) -> ArtifactScheduleDeliveryError {
    ArtifactScheduleDeliveryError::Storage(error.to_string())
}

#[derive(Debug, Error)]
pub enum ArtifactScheduleDeliveryError {
    #[error("artifact schedule-delivery queue configuration is invalid")]
    InvalidConfiguration,
    #[error("artifact schedule-delivery request is invalid")]
    InvalidRequest,
    #[error("artifact schedule-delivery worker identity is invalid")]
    InvalidWorker,
    #[error("artifact schedule-delivery completion is invalid")]
    InvalidCompletion,
    #[error("artifact schedule-delivery installation is not active for the tenant")]
    InstallationUnavailable,
    #[error("artifact schedule-delivery installation identity is inconsistent")]
    InvalidInstallationIdentity,
    #[error("artifact schedule-delivery binding is not admitted")]
    BindingUnavailable,
    #[error("artifact schedule-delivery slot conflicts with a changed schedule contract")]
    ScheduleChanged,
    #[error("artifact schedule-delivery claim was lost or expired")]
    ClaimLost,
    #[error("artifact schedule-delivery storage failed: {0}")]
    Storage(String),
}

#[cfg(test)]
mod lease_clock_tests {
    use super::*;
    use sea_orm::{Database, DbBackend, TransactionTrait};

    #[test]
    fn postgres_schedule_lease_uses_wall_clock() {
        assert!(lease_expression(SupportedBackend::Postgres, 1).contains("clock_timestamp()"));
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL"]
    async fn postgres_schedule_lease_is_live_after_transaction_wait() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("test database URL");
        let db = Database::connect(url).await.unwrap();
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared("SELECT pg_sleep(1.2)").await.unwrap();
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!(
                    "SELECT {} > clock_timestamp() AS live",
                    lease_expression(SupportedBackend::Postgres, 1)
                ),
                vec![1_i64.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert!(row.try_get::<bool>("", "live").unwrap());
        tx.rollback().await.unwrap();
    }
}
