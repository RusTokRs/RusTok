use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set,
    Statement, TransactionTrait,
    sea_query::{LockBehavior, LockType},
};
use serde_json::from_value;
use uuid::Uuid;

use rustok_core::events::{EventDispatchFence, EventTransport, with_event_dispatch_fence};
use rustok_core::{Error, Result};
use rustok_events::{ContractEventEnvelope, EventEnvelope};

use crate::entity::SysEventStatus;
use crate::ports::OutboxRelayRunOnceProjection;
use crate::{attempts, checkpoints, entity};

/// Upper bound on rows claimed in one relay pass. Matches the server
/// runtime cap so a library caller cannot materialise an unbounded batch.
pub const MAX_RELAY_BATCH_SIZE: u64 = 10_000;
/// Upper bound on local and cluster-policy simultaneous dispatches.
pub const MAX_RELAY_CONCURRENCY: usize = 1_024;
const MAX_RELAY_INTERVAL: Duration = Duration::from_secs(3650 * 86_400);

#[derive(Clone, Debug)]
pub struct RelayConfig {
    pub batch_size: u64,
    pub max_attempts: i32,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    pub max_concurrency: usize,
    pub claim_ttl: Duration,
    /// Hard bound on one transport dispatch. Must stay strictly below
    /// `claim_ttl`: a dispatch that outlives its claim lease can be
    /// reclaimed and delivered a second time while the first attempt is
    /// still running, and its completion update is then rejected.
    pub publish_timeout: Duration,
    pub worker_id: String,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            batch_size: 100,
            max_attempts: 5,
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            max_concurrency: 8,
            claim_ttl: Duration::from_secs(60),
            publish_timeout: Duration::from_secs(30),
            worker_id: format!("relay-{}", Uuid::new_v4()),
        }
    }
}

impl RelayConfig {
    pub fn validate(&self) -> Result<()> {
        if self.batch_size == 0 || self.batch_size > MAX_RELAY_BATCH_SIZE {
            return Err(Error::Validation(format!(
                "outbox relay batch_size must be between 1 and {MAX_RELAY_BATCH_SIZE}"
            )));
        }
        if self.max_concurrency > MAX_RELAY_CONCURRENCY {
            return Err(Error::Validation(format!(
                "outbox relay max_concurrency must not exceed {MAX_RELAY_CONCURRENCY}"
            )));
        }
        if self.publish_timeout.is_zero() {
            return Err(Error::Validation(
                "outbox relay publish_timeout must be greater than zero".to_string(),
            ));
        }
        if self.claim_ttl.saturating_sub(self.publish_timeout) <= Duration::from_millis(1) {
            return Err(Error::Validation(
                "outbox relay claim_ttl must exceed publish_timeout by more than one millisecond"
                    .to_string(),
            ));
        }
        if self.max_attempts <= 0 {
            return Err(Error::Validation(
                "outbox relay max_attempts must be greater than zero".to_string(),
            ));
        }
        if self.max_concurrency == 0 {
            return Err(Error::Validation(
                "outbox relay max_concurrency must be greater than zero".to_string(),
            ));
        }
        if self.claim_ttl.is_zero() {
            return Err(Error::Validation(
                "outbox relay claim_ttl must be greater than zero".to_string(),
            ));
        }
        // `claimed_by` is capped at 128 bytes and also carries a per-claim
        // fencing nonce (`{worker_id}:{uuid}`), so the worker id itself must
        // leave room for it.
        if self.worker_id.contains('\0')
            || self.worker_id.trim().is_empty()
            || self.worker_id.len() > 64
        {
            return Err(Error::Validation(
                "outbox relay worker_id must contain 1 to 64 bytes without NUL".to_string(),
            ));
        }
        if self.backoff_base < Duration::from_millis(1) {
            return Err(Error::Validation(
                "outbox relay backoff_base must be at least one millisecond".to_string(),
            ));
        }
        if self.backoff_max < self.backoff_base {
            return Err(Error::Validation(
                "outbox relay backoff_max must be greater than or equal to backoff_base"
                    .to_string(),
            ));
        }
        if !self.backoff_base.subsec_nanos().is_multiple_of(1_000_000)
            || !self.backoff_max.subsec_nanos().is_multiple_of(1_000_000)
        {
            return Err(Error::Validation(
                "outbox retry backoff must use whole milliseconds".into(),
            ));
        }
        if !self.claim_ttl.subsec_nanos().is_multiple_of(1_000_000) {
            return Err(Error::Validation(
                "outbox claim_ttl must use whole milliseconds".to_string(),
            ));
        }
        if self.claim_ttl > MAX_RELAY_INTERVAL || self.backoff_max > MAX_RELAY_INTERVAL {
            return Err(Error::Validation(
                "outbox relay intervals must not exceed 3650 days".to_string(),
            ));
        }
        Ok(())
    }

    /// Verify the durable shared policy before starting broker resources.
    pub async fn verify_execution_admission(&self, db: &DatabaseConnection) -> Result<()> {
        let txn = db.begin().await?;
        self.verify_execution_admission_in_tx(&txn).await?;
        txn.commit().await?;
        Ok(())
    }

    /// Verify or bind the relay policy in the transaction activating Outbox.
    /// Call before any other SQL so PostgreSQL can select READ COMMITTED.
    pub async fn verify_execution_admission_in_tx(&self, txn: &DatabaseTransaction) -> Result<()> {
        self.validate()?;
        self.lock_execution_policy(txn, false).await?;
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared(
                "LOCK TABLE outbox_admission_waiters IN ACCESS SHARE MODE NOWAIT",
            )
            .await?;
        }
        txn.query_all_raw(Statement::from_string(
            txn.get_database_backend(),
            "SELECT ticket, incarnation, expires_at_ms FROM outbox_admission_waiters LIMIT 0",
        ))
        .await?;
        rustok_outbox_storage::database_now(txn).await?;
        Ok(())
    }

    // Lock order: execution policy -> sys_events. No broker I/O under
    // this lock. READ COMMITTED sees all preceding committed admissions.
    async fn lock_execution_policy(
        &self,
        txn: &DatabaseTransaction,
        claiming: bool,
    ) -> Result<u64> {
        let backend = txn.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => {
                txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                    .await?;
                // Reserve the write relation mode before the row: initial
                // binding and the claim guard may both write this singleton.
                txn.execute_unprepared("LOCK TABLE outbox_execution_policy IN ROW EXCLUSIVE MODE")
                    .await?;
                let locked = txn
                    .query_one_raw(Statement::from_string(
                        backend,
                        "SELECT id FROM outbox_execution_policy WHERE id = 1 FOR UPDATE",
                    ))
                    .await?;
                if locked.is_none() {
                    return Err(Error::External("outbox execution policy is missing".into()));
                }
                // A policy binding trigger reads sys_events. Claims also
                // need its write mode: acquire it before counting/locking
                // candidates, without waiting behind a relation fence.
                let event_lock = if claiming {
                    "LOCK TABLE sys_events IN ROW EXCLUSIVE MODE NOWAIT"
                } else {
                    "LOCK TABLE sys_events IN ACCESS SHARE MODE NOWAIT"
                };
                txn.execute_unprepared(event_lock).await?;
                txn.execute_unprepared(
                    "LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT",
                )
                .await?;
            }
            DatabaseBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE outbox_execution_policy SET max_in_flight = max_in_flight WHERE 1 = 0",
                )
                .await?;
            }
            _ => {
                return Err(Error::Validation(
                    "unsupported outbox execution backend".into(),
                ));
            }
        }
        let (cap, persisted_ttl, attempts, base, max) = Self::read_execution_policy(txn).await?;
        let ttl = i64::try_from(self.claim_ttl.as_millis())
            .map_err(|_| Error::Validation("outbox claim TTL is out of range".into()))?;
        let expected_attempts = i64::from(self.max_attempts);
        let expected_base = i64::try_from(self.backoff_base.as_millis())
            .map_err(|_| Error::Validation("outbox retry base is out of range".into()))?;
        let expected_max = i64::try_from(self.backoff_max.as_millis())
            .map_err(|_| Error::Validation("outbox retry maximum is out of range".into()))?;
        if !(1..=MAX_RELAY_CONCURRENCY as i64).contains(&cap) || ttl <= 1 {
            return Err(Error::Validation(
                "invalid durable outbox execution policy".into(),
            ));
        }
        if persisted_ttl.is_some_and(|stored| stored != ttl) {
            return Err(Error::Validation("outbox relay claim_ttl differs from durable execution policy; coordinated reconfiguration required".into()));
        }
        let expected_retry = (
            Some(expected_attempts),
            Some(expected_base),
            Some(expected_max),
        );
        let persisted_retry = (attempts, base, max);
        if persisted_retry != (None, None, None) && persisted_retry != expected_retry {
            return Err(Error::Validation("outbox retry settings differ from durable execution policy; coordinated reconfiguration required".into()));
        }
        if persisted_ttl.is_none() || persisted_retry == (None, None, None) {
            let sql = match backend {
                DatabaseBackend::Postgres => {
                    "UPDATE outbox_execution_policy SET claim_ttl_ms = $1, retry_max_attempts = $2, retry_backoff_base_ms = $3, retry_backoff_max_ms = $4 WHERE id = 1"
                }
                DatabaseBackend::Sqlite => {
                    "UPDATE outbox_execution_policy SET claim_ttl_ms = ?, retry_max_attempts = ?, retry_backoff_base_ms = ?, retry_backoff_max_ms = ? WHERE id = 1"
                }
                _ => {
                    return Err(Error::Validation(
                        "unsupported outbox execution backend".into(),
                    ));
                }
            };
            let changed = txn
                .execute_raw(Statement::from_sql_and_values(
                    backend,
                    sql,
                    [
                        ttl.into(),
                        expected_attempts.into(),
                        expected_base.into(),
                        expected_max.into(),
                    ],
                ))
                .await?;
            if changed.rows_affected() != 1
                || Self::read_execution_policy(txn).await?
                    != (
                        cap,
                        Some(ttl),
                        expected_retry.0,
                        expected_retry.1,
                        expected_retry.2,
                    )
            {
                return Err(Error::External(
                    "outbox execution policy binding readback mismatch".into(),
                ));
            }
        }
        Ok(cap as u64)
    }

    async fn read_execution_policy(
        txn: &DatabaseTransaction,
    ) -> Result<(i64, Option<i64>, Option<i64>, Option<i64>, Option<i64>)> {
        let row = txn.query_one_raw(Statement::from_string(txn.get_database_backend(),
            "SELECT max_in_flight, claim_ttl_ms, retry_max_attempts, retry_backoff_base_ms, retry_backoff_max_ms FROM outbox_execution_policy WHERE id = 1",
        )).await?.ok_or_else(|| Error::External("outbox execution policy is missing".into()))?;
        Ok((
            row.try_get("", "max_in_flight")?,
            row.try_get("", "claim_ttl_ms")?,
            row.try_get("", "retry_max_attempts")?,
            row.try_get("", "retry_backoff_base_ms")?,
            row.try_get("", "retry_backoff_max_ms")?,
        ))
    }

    // The admission transaction still owns the policy row. Verify that
    // event writes (including their triggers) did not rewrite the budget.
    async fn verify_locked_execution_policy(
        &self,
        txn: &DatabaseTransaction,
        cap: u64,
    ) -> Result<()> {
        let millis = |duration: Duration| {
            i64::try_from(duration.as_millis()).map_err(|_| {
                Error::Validation("outbox execution policy interval is out of range".into())
            })
        };
        let expected = (
            cap as i64,
            Some(millis(self.claim_ttl)?),
            Some(i64::from(self.max_attempts)),
            Some(millis(self.backoff_base)?),
            Some(millis(self.backoff_max)?),
        );
        if Self::read_execution_policy(txn).await? != expected {
            return Err(Error::External(
                "outbox execution policy changed during claim admission".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct RelayMetrics {
    success_total: AtomicU64,
    failure_total: AtomicU64,
    retry_total: AtomicU64,
    dlq_total: AtomicU64,
    latency_ms_total: AtomicU64,
    processed_total: AtomicU64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RelayMetricsSnapshot {
    pub success_total: u64,
    pub failure_total: u64,
    pub retry_total: u64,
    pub dlq_total: u64,
    pub latency_ms_total: u64,
    pub processed_total: u64,
}

impl RelayMetrics {
    fn snapshot(&self) -> RelayMetricsSnapshot {
        RelayMetricsSnapshot {
            success_total: self.success_total.load(Ordering::Relaxed),
            failure_total: self.failure_total.load(Ordering::Relaxed),
            retry_total: self.retry_total.load(Ordering::Relaxed),
            dlq_total: self.dlq_total.load(Ordering::Relaxed),
            latency_ms_total: self.latency_ms_total.load(Ordering::Relaxed),
            processed_total: self.processed_total.load(Ordering::Relaxed),
        }
    }
}

enum DispatchOutcome {
    Succeeded,
    Retried,
    DeadLettered,
}

pub(crate) enum RelayEnvelope {
    Root(EventEnvelope),
    Contract(ContractEventEnvelope),
}

impl RelayEnvelope {
    fn event_type(&self) -> &str {
        match self {
            Self::Root(envelope) => envelope.event_type.as_str(),
            Self::Contract(envelope) => envelope.event_type(),
        }
    }

    fn identity(&self) -> (Uuid, Uuid) {
        match self {
            Self::Root(envelope) => (envelope.id, envelope.tenant_id),
            Self::Contract(envelope) => (envelope.id(), envelope.tenant_id()),
        }
    }

    fn schema_version(&self) -> u16 {
        match self {
            Self::Root(envelope) => envelope.schema_version,
            Self::Contract(envelope) => envelope.schema_version(),
        }
    }
}

/// A transport whose committed primary acceptance proves its entire delivery
/// obligation, not just one leg of a fanout. Both publish methods must use
/// `publish_primary_with_checkpoint` with local_required=false and
/// checkpoint_enabled=true. Verify the same live route as publication
/// without sending or performing local effects.
#[async_trait::async_trait]
pub trait BrokerOnlyRecoveryTransport: EventTransport {
    async fn verify_recovery_route(&self, route: &str) -> Result<()>;
}

/// Polls `sys_events`, claims due rows, and dispatches them to the target
/// transport with retry/backoff and DLQ semantics.
///
/// Delivery is at-least-once and **unordered**: rows are claimed in
/// `created_at` order but dispatched with up to
/// `RelayConfig::max_concurrency` in flight, so events belonging to one
/// tenant or aggregate may reach the transport out of order. Consumers
/// must be idempotent and tolerant of reordering and duplicate delivery.
#[derive(Clone)]
pub struct OutboxRelay {
    db: DatabaseConnection,
    target: Arc<dyn EventTransport>,
    config: RelayConfig,
    metrics: Arc<RelayMetrics>,
    pass_lock: Arc<tokio::sync::Mutex<()>>,
    admission_incarnation: Uuid,
    delivery_route: String,
    broker_only_recovery: Option<Arc<dyn BrokerOnlyRecoveryTransport>>,
}

impl std::fmt::Debug for OutboxRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutboxRelay")
            .field("config", &self.config)
            .field("metrics", &self.metrics.snapshot())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
enum AttemptAdmission {
    Ready(Uuid),
    BudgetExhausted,
    RouteConflict,
}

#[derive(Clone)]
struct DeliveryScope {
    relay: OutboxRelay,
    model: entity::Model,
    attempt_id: Uuid,
    deadline: Instant,
}

impl DeliveryScope {
    fn ensure_effect_budget(&self) -> Result<()> {
        if Instant::now() >= self.deadline {
            return Err(Error::External(
                "outbox dispatch effect deadline expired".into(),
            ));
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl EventDispatchFence for DeliveryScope {
    async fn check(&self, event_id: &str) -> Result<()> {
        if Uuid::parse_str(event_id).ok() != Some(self.model.id) {
            return Err(Error::Validation(
                "outbox effect event does not match dispatch scope".into(),
            ));
        }
        self.ensure_effect_budget()?;
        let txn = self.relay.db.begin().await?;
        self.relay.lock_delivery_scope(&txn, self).await?;
        txn.commit().await?;
        self.ensure_effect_budget()
    }
}

tokio::task_local! {
    static DELIVERY_SCOPE: DeliveryScope;
}

/// Execute the primary leg of broker-only delivery or acknowledged fanout.
/// Only the current relay task can record/skip durable acceptance. Checkpoint-enabled callers
/// without that scope fail closed. Do not spawn this call into another task.
pub async fn publish_primary_with_checkpoint<F>(
    event_id: Uuid,
    local_required: bool,
    checkpoint_enabled: bool,
    publish: F,
) -> Result<()>
where
    F: std::future::Future<Output = Result<()>> + Send,
{
    let Ok(scope) = DELIVERY_SCOPE.try_with(Clone::clone) else {
        if checkpoint_enabled {
            return Err(Error::Validation(
                "checkpoint-enabled fanout requires an outbox dispatch scope".into(),
            ));
        }
        return publish.await;
    };
    if scope.model.id != event_id {
        return Err(Error::Validation(
            "outbox fanout event does not match dispatch scope".into(),
        ));
    }
    scope.ensure_effect_budget()?;
    let skip = scope
        .relay
        .prepare_primary(&scope, local_required, checkpoint_enabled)
        .await?;
    scope.ensure_effect_budget()?;
    if skip {
        return Ok(());
    }
    publish.await?;
    if checkpoint_enabled {
        scope.relay.confirm_primary(&scope).await?;
    }
    Ok(())
}

#[cfg(feature = "iggy")]
pub(crate) fn require_broker_only_route(route: &str) -> Result<()> {
    let valid = DELIVERY_SCOPE.try_with(|scope| {
        scope.relay.broker_only_recovery.is_some() && scope.relay.delivery_route == route
    });
    if matches!(valid, Ok(true)) {
        return Ok(());
    }
    Err(Error::Validation(
        "Iggy broker delivery does not match the active relay route".into(),
    ))
}

fn validate_checkpoint_delivery_route(route: &str) -> Result<()> {
    if route.trim().is_empty() || route.trim() != route || route == "unclassified" {
        return Err(Error::Validation(
            "checkpointed outbox delivery requires an explicit stable route identity".to_string(),
        ));
    }
    Ok(())
}

impl OutboxRelay {
    pub fn new(db: DatabaseConnection, target: Arc<dyn EventTransport>) -> Self {
        Self {
            db,
            target,
            config: RelayConfig::default(),
            metrics: Arc::new(RelayMetrics::default()),
            pass_lock: Arc::new(tokio::sync::Mutex::new(())),
            admission_incarnation: Uuid::new_v4(),
            delivery_route: "unclassified".into(),
            broker_only_recovery: None,
        }
    }

    /// The same concrete broker-only target verifies recovery and publishes.
    pub fn new_broker_only<T: BrokerOnlyRecoveryTransport + 'static>(
        db: DatabaseConnection,
        target: Arc<T>,
    ) -> Self {
        let mut relay = Self::new(db, target.clone());
        relay.broker_only_recovery = Some(target);
        relay
    }

    pub fn with_config(mut self, config: RelayConfig) -> Self {
        self.config = config;
        self
    }

    /// Stable host-owned route identity, including the delivery profile.
    /// Existing event routes are never silently rebound.
    pub fn with_delivery_route(mut self, route: impl Into<String>) -> Self {
        self.delivery_route = route.into();
        self
    }

    /// Refuses managed relay startup while the queue contains unfinished work
    /// bound to a different route. This read-only preflight assumes conflicting
    /// relays are quiescent. Dispatch still verifies each pinned route.
    pub async fn verify_startup_route(&self) -> Result<()> {
        self.validate_config()?;
        validate_checkpoint_delivery_route(&self.delivery_route)?;
        let backend = self.db.get_database_backend();
        let route_parameter = match backend {
            DatabaseBackend::Postgres => "$1",
            DatabaseBackend::Sqlite => "?",
            _ => {
                return Err(Error::Validation(
                    "unsupported outbox route preflight database".into(),
                ));
            }
        };
        let conflict = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                format!(
                    "SELECT pending.id AS event_id, checkpoint.route_key
                 FROM sys_events AS pending
                 JOIN outbox_delivery_checkpoints AS checkpoint ON checkpoint.event_id = pending.id
                 WHERE pending.status = 'pending' AND checkpoint.route_key <> {route_parameter}
                 LIMIT 1"
                ),
                [self.delivery_route.clone().into()],
            ))
            .await?;
        if let Some(conflict) = conflict {
            let id = conflict.try_get::<Uuid>("", "event_id")?;
            let route = conflict.try_get::<String>("", "route_key")?;
            return Err(Error::Validation(format!(
                "outbox event {id} is still pending on route {route:?}; finish that route before starting {:?}",
                self.delivery_route,
            )));
        }
        Ok(())
    }

    pub fn metrics(&self) -> RelayMetricsSnapshot {
        self.metrics.snapshot()
    }

    // A positive bounded pause gives competing processes a chance to
    // reserve released capacity and avoids synchronized polling. This is
    // deliberately not a distributed fairness guarantee.
    fn admission_delay(minimum: Duration, sample: u128) -> Duration {
        let span_ms = (minimum.as_millis() / 10).clamp(8, 100);
        minimum.saturating_add(Duration::from_millis(1 + (sample % span_ms) as u64))
    }

    /// Delay between background passes. Preserve the caller's minimum
    /// polling interval and apply bounded independent jitter even on success.
    /// Call outside any transaction; one-shot operator calls need no delay.
    pub fn next_poll_delay(minimum: Duration) -> Duration {
        Self::admission_delay(minimum, Uuid::new_v4().as_u128())
    }

    pub async fn run(&self) -> Result<()> {
        self.validate_config()?;
        loop {
            let minimum = match self.process_pending_once(None).await {
                Ok(0) => Duration::from_millis(100),
                Ok(_) => Duration::ZERO,
                Err(e) => {
                    tracing::error!("Relay processing error: {}", e);
                    Duration::from_secs(1)
                }
            };
            tokio::time::sleep(Self::next_poll_delay(minimum)).await;
        }
    }

    pub async fn process_pending_once(&self, max_batch_hint: Option<u64>) -> Result<usize> {
        Ok(self
            .process_pending_once_report(max_batch_hint)
            .await?
            .claimed_count)
    }

    pub(crate) async fn process_pending_once_report(
        &self,
        max_batch_hint: Option<u64>,
    ) -> Result<OutboxRelayRunOnceProjection> {
        self.validate_config()?;
        if max_batch_hint == Some(0) {
            return Err(Error::Validation(
                "outbox max_batch_hint must be greater than zero".to_string(),
            ));
        }
        let batch_size = max_batch_hint
            .unwrap_or(self.config.batch_size)
            .min(self.config.batch_size) as usize;
        // Keep the pass guard alive inside each spawned task as well. Dropping
        // a timed-out pass aborts its JoinSet, but a later pass must wait until
        // those tasks have actually released their guard clones.
        let guard = Arc::new(self.pass_lock.clone().lock_owned().await);
        let eligible_at = rustok_outbox_storage::observe_database_clock(&self.db).await?;
        let mut cursor = None;
        let mut report = OutboxRelayRunOnceProjection {
            claimed_count: 0,
            success_total: 0,
            failure_total: 0,
            retry_total: 0,
            dlq_total: 0,
            processed_total: 0,
        };

        let mut tasks = tokio::task::JoinSet::new();
        let mut first_error = None;
        let mut attempted_admission = false;
        loop {
            if first_error.is_none()
                && report.claimed_count < batch_size
                && tasks.len() < self.config.max_concurrency
            {
                let limit = (batch_size - report.claimed_count)
                    .min(self.config.max_concurrency - tasks.len());
                // A hot sliding window must not immediately reacquire
                // every newly released slot. The pause is outside SQL
                // ownership; existing dispatch tasks continue independently.
                if attempted_admission {
                    tokio::time::sleep(Self::next_poll_delay(Duration::ZERO)).await;
                }
                attempted_admission = true;
                // A claim error must not abort already running publications.
                match self.claim_batch(limit as u64, eligible_at, cursor).await {
                    Ok(claimed) => {
                        if let Some(last) = claimed.last() {
                            cursor = Some((last.created_at, last.id));
                        }
                        report.claimed_count += claimed.len();
                        for model in claimed {
                            let relay = self.clone();
                            let task_guard = Arc::clone(&guard);
                            tasks.spawn(async move {
                                let _guard = task_guard;
                                relay.process_claimed_event(&model).await
                            });
                        }
                    }
                    Err(error) => first_error = Some(error),
                }
            }
            // If other processes own the capacity, return rather than spin.
            let Some(result) = tasks.join_next().await else {
                break;
            };
            match result {
                Ok(Ok(outcome)) => {
                    report.processed_total += 1;
                    match outcome {
                        DispatchOutcome::Succeeded => report.success_total += 1,
                        DispatchOutcome::Retried => {
                            report.failure_total += 1;
                            report.retry_total += 1;
                        }
                        DispatchOutcome::DeadLettered => {
                            report.failure_total += 1;
                            report.dlq_total += 1;
                        }
                    }
                }
                Ok(Err(error)) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
                Err(error) => {
                    tracing::error!(error = ?error, "Outbox relay dispatch task failed");
                    if first_error.is_none() {
                        first_error = Some(Error::External(format!(
                            "outbox relay dispatch task failed: {error}"
                        )));
                    }
                }
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(report)
    }

    fn validate_config(&self) -> Result<()> {
        self.config.validate()?;
        if self.delivery_route.is_empty()
            || self.delivery_route.contains('\0')
            || self.delivery_route.len() > 128
            || self.delivery_route.trim() != self.delivery_route
            || (self.broker_only_recovery.is_some() && self.delivery_route == "unclassified")
        {
            return Err(Error::Validation(
                "invalid outbox delivery route key".into(),
            ));
        }
        Ok(())
    }

    // SQLite's datetime storage accepts several text encodings. Compare
    // parsed instants, not their lexical order, on both claim passes.
    fn retry_due_at(backend: DatabaseBackend, eligible_at: DateTime<Utc>) -> Condition {
        let condition = Condition::any().add(entity::Column::NextAttemptAt.is_null());
        if backend == DatabaseBackend::Sqlite {
            condition.add(sea_orm::sea_query::Expr::cust_with_values(
                "julianday(next_attempt_at) <= julianday(?)",
                [sea_orm::Value::from(eligible_at)],
            ))
        } else {
            condition.add(entity::Column::NextAttemptAt.lte(eligible_at))
        }
    }

    // SQLite accepts offset-bearing and differently formatted timestamps.
    // Use the same parsed millisecond epoch as the SQL capacity guard.
    fn claim_live_after(backend: DatabaseBackend, cutoff: DateTime<Utc>) -> Condition {
        if backend == DatabaseBackend::Sqlite {
            Condition::all().add(sea_orm::sea_query::Expr::cust_with_values(
                "CAST(ROUND((julianday(claimed_at) - 2440587.5) * 86400000) AS INTEGER) > ?",
                [sea_orm::Value::from(cutoff.timestamp_millis())],
            ))
        } else {
            Condition::all().add(entity::Column::ClaimedAt.gt(cutoff))
        }
    }

    fn claim_reclaimable_at(backend: DatabaseBackend, cutoff: DateTime<Utc>) -> Condition {
        let condition = Condition::any().add(entity::Column::ClaimedAt.is_null());
        if backend == DatabaseBackend::Sqlite {
            condition.add(sea_orm::sea_query::Expr::cust_with_values(
                "CAST(ROUND((julianday(claimed_at) - 2440587.5) * 86400000) AS INTEGER) <= ?",
                [sea_orm::Value::from(cutoff.timestamp_millis())],
            ))
        } else {
            condition.add(entity::Column::ClaimedAt.lte(cutoff))
        }
    }

    // SQLite accepts offset-bearing timestamps and normalizes them when
    // SeaORM decodes the model. Use the same parsed ordering for selection,
    // the continuation predicate and exact batch readback.
    fn order_claims(
        query: sea_orm::Select<entity::Entity>,
        backend: DatabaseBackend,
    ) -> sea_orm::Select<entity::Entity> {
        let query = if backend == DatabaseBackend::Sqlite {
            query.order_by_asc(sea_orm::sea_query::Expr::cust("julianday(created_at)"))
        } else {
            query.order_by_asc(entity::Column::CreatedAt)
        };
        query.order_by_asc(entity::Column::Id)
    }

    async fn claim_batch(
        &self,
        batch_size: u64,
        eligible_at: DateTime<Utc>,
        cursor: Option<(DateTime<Utc>, Uuid)>,
    ) -> Result<Vec<entity::Model>> {
        let txn = self.db.begin().await?;
        let backend = txn.get_database_backend();
        let cap = self.config.lock_execution_policy(&txn, true).await?;
        crate::admission::reserve(&txn).await?;
        let claim_ttl = chrono::Duration::from_std(self.config.claim_ttl)
            .map_err(|_| Error::Validation("outbox relay claim_ttl is out of range".to_string()))?;
        let stale_before = eligible_at.checked_sub_signed(claim_ttl).ok_or_else(|| {
            Error::Validation("outbox relay lease cutoff is out of range".to_string())
        })?;
        // The pass horizon fixes due/reclaim eligibility, not capacity.
        // An unrelated reservation expiring during a long pass must free
        // a slot without making its own row reclaimable in that pass.
        let admission_now = rustok_outbox_storage::database_now(&txn).await?;
        if admission_now < eligible_at {
            return Err(Error::External(
                "outbox clock regressed within relay pass".to_string(),
            ));
        }
        let live_cutoff = admission_now.checked_sub_signed(claim_ttl).ok_or_else(|| {
            Error::Validation("outbox relay capacity cutoff is out of range".to_string())
        })?;
        let active = entity::Entity::find()
            .filter(entity::Column::Status.eq(SysEventStatus::Pending))
            .filter(Self::claim_live_after(backend, live_cutoff))
            .count(&txn)
            .await?;
        let capacity = batch_size.min(cap.saturating_sub(active));
        // Fencing owner for this claim pass: unique per pass, so two relay
        // processes configured with the same worker_id (and two passes of
        // the same process) can never complete each other's claims. The
        // completion updates match on this exact value.
        let worker_id = format!("{}:{}", self.config.worker_id, Uuid::new_v4());

        let mut candidates_query = Self::order_claims(
            entity::Entity::find()
                .filter(entity::Column::Status.eq(SysEventStatus::Pending))
                .filter(Self::retry_due_at(backend, eligible_at))
                .filter(Self::claim_reclaimable_at(backend, stale_before)),
            backend,
        )
        // Even when full, probe one eligible row before registering a
        // waiter. A worker with no work must not hold up the queue.
        .limit(capacity.max(1));
        if let Some((created_at, id)) = cursor {
            let after_cursor = if backend == DatabaseBackend::Sqlite {
                Condition::any()
                    .add(sea_orm::sea_query::Expr::cust_with_values(
                        "julianday(created_at) > julianday(?)",
                        [sea_orm::Value::from(created_at)],
                    ))
                    .add(
                        Condition::all()
                            .add(sea_orm::sea_query::Expr::cust_with_values(
                                "julianday(created_at) = julianday(?)",
                                [sea_orm::Value::from(created_at)],
                            ))
                            .add(entity::Column::Id.gt(id)),
                    )
            } else {
                Condition::any()
                    .add(entity::Column::CreatedAt.gt(created_at))
                    .add(
                        Condition::all()
                            .add(entity::Column::CreatedAt.eq(created_at))
                            .add(entity::Column::Id.gt(id)),
                    )
            };
            candidates_query = candidates_query.filter(after_cursor);
        }
        let mut candidates = if backend == DatabaseBackend::Postgres {
            candidates_query
                .lock_with_behavior(LockType::Update, LockBehavior::SkipLocked)
                .all(&txn)
                .await?
        } else {
            candidates_query.all(&txn).await?
        };

        let now = rustok_outbox_storage::database_now(&txn).await?;
        if now < admission_now {
            return Err(Error::External(
                "outbox clock regressed during claim admission".to_string(),
            ));
        }
        let turn = crate::admission::request(
            &txn,
            self.admission_incarnation,
            now.timestamp_millis(),
            !candidates.is_empty(),
            capacity,
        )
        .await?;
        if !turn.admitted {
            self.config
                .verify_locked_execution_policy(&txn, cap)
                .await?;
            txn.commit().await?;
            return Ok(Vec::new());
        }
        if turn.contested {
            candidates.truncate(1);
        }
        let candidate_ids: Vec<Uuid> = candidates.iter().map(|m| m.id).collect();
        let claimed_count = entity::Entity::update_many()
            .filter(entity::Column::Id.is_in(candidate_ids.clone()))
            .filter(entity::Column::Status.eq(SysEventStatus::Pending))
            .filter(Self::retry_due_at(backend, eligible_at))
            .filter(Self::claim_reclaimable_at(backend, stale_before))
            .set(entity::ActiveModel {
                claimed_by: Set(Some(worker_id.clone())),
                claimed_at: Set(Some(now)),
                ..Default::default()
            })
            .exec(&txn)
            .await?
            .rows_affected;
        // Both backends hold the admission writer fence; PostgreSQL also
        // locks every selected candidate. A short write is an invariant
        // failure, not a successful empty batch.
        if claimed_count != candidate_ids.len() as u64 {
            return Err(Error::External(
                "outbox claim batch write was incomplete".into(),
            ));
        }

        let claimed = Self::order_claims(
            entity::Entity::find()
                .filter(entity::Column::Id.is_in(candidate_ids))
                .filter(entity::Column::Status.eq(SysEventStatus::Pending))
                .filter(entity::Column::ClaimedBy.eq(worker_id.clone()))
                .filter(entity::Column::ClaimedAt.eq(now)),
            backend,
        )
        .all(&txn)
        .await?;

        if claimed.len() as u64 != claimed_count {
            return Err(Error::External(
                "outbox claim batch readback did not match the write".into(),
            ));
        }
        for (mut expected, saved) in candidates.into_iter().zip(&claimed) {
            expected.claimed_by = Some(worker_id.clone());
            expected.claimed_at = Some(now);
            if &expected != saved {
                return Err(Error::External(format!(
                    "outbox event {} claim batch transition readback mismatch",
                    expected.id
                )));
            }
        }
        self.config
            .verify_locked_execution_policy(&txn, cap)
            .await?;
        turn.verify(&txn).await?;
        txn.commit().await?;
        Ok(claimed)
    }

    // A claim may expire during scheduling or database contention.
    // Re-arm only the exact pending claim, before invoking the target.
    async fn refresh_claim(&self, model: &entity::Model) -> Result<entity::Model> {
        if model.claimed_by.is_none() || model.claimed_at.is_none() {
            return Err(Error::External(format!(
                "outbox event {} has no dispatch claim",
                model.id
            )));
        }
        let txn = self.db.begin().await?;
        let cap = self.config.lock_execution_policy(&txn, true).await?;
        // PostgreSQL takes the source row NOWAIT; SQLite already owns the
        // database writer through execution-policy admission. Neither needs
        // a synthetic event UPDATE before sampling the lease.
        let query = entity::Entity::find_by_id(model.id)
            .filter(entity::Column::Status.eq(SysEventStatus::Pending))
            .filter(entity::Column::ClaimedBy.eq(model.claimed_by.clone()))
            .filter(entity::Column::ClaimedAt.eq(model.claimed_at));
        let current = if txn.get_database_backend() == DatabaseBackend::Postgres {
            query
                .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
                .one(&txn)
                .await?
        } else {
            query.one(&txn).await?
        };
        if current.as_ref() != Some(model) {
            return Err(Error::External(format!(
                "outbox event {} claim snapshot changed before refresh",
                model.id
            )));
        }
        let now = rustok_outbox_storage::database_now(&txn).await?;
        let claimed_at = model
            .claimed_at
            .ok_or_else(|| Error::External("missing outbox claim timestamp".into()))?;
        let ttl = chrono::Duration::from_std(self.config.claim_ttl)
            .map_err(|_| Error::Validation("outbox relay claim_ttl is out of range".to_string()))?;
        if claimed_at > now || now.signed_duration_since(claimed_at) >= ttl {
            txn.rollback().await?;
            return Err(Error::External(format!(
                "outbox event {} claim expired before dispatch",
                model.id
            )));
        }
        // Rotate the token even when renewal occurs in the same clock tick.
        let token = format!("{}:{}", self.config.worker_id, Uuid::new_v4());
        let result = entity::Entity::update_many()
            .filter(entity::Column::Id.eq(model.id))
            .filter(entity::Column::Status.eq(SysEventStatus::Pending))
            .filter(entity::Column::ClaimedBy.eq(model.claimed_by.clone()))
            .filter(entity::Column::ClaimedAt.eq(model.claimed_at))
            .set(entity::ActiveModel {
                claimed_by: Set(Some(token.clone())),
                claimed_at: Set(Some(now)),
                ..Default::default()
            })
            .exec(&txn)
            .await?;
        self.ensure_claim_owned(model.id, result.rows_affected)?;
        let mut expected = model.clone();
        expected.claimed_by = Some(token);
        expected.claimed_at = Some(now);
        Self::verify_event_state(&txn, &expected).await?;
        self.config
            .verify_locked_execution_policy(&txn, cap)
            .await?;
        txn.commit().await?;
        Ok(expected)
    }

    async fn process_claimed_event(&self, model: &entity::Model) -> Result<DispatchOutcome> {
        let started = Instant::now();
        let refreshed = self.refresh_claim(model).await?;
        let model = &refreshed;
        let event_id = model.id;
        if let Some(outcome) = self.recover_interrupted_attempt(model).await? {
            self.record_processed(
                &model.event_type,
                started.elapsed().as_millis() as u64,
                matches!(&outcome, DispatchOutcome::Succeeded),
            );
            return Ok(outcome);
        }
        // A drained policy change can lower the budget below an already
        // pending row's history. Recover old evidence first, then quarantine
        // without admitting any further external effect.
        if model.retry_count >= self.config.max_attempts {
            let outcome = self
                .mark_failed_attempt(
                    model,
                    Error::Validation(
                        "outbox durable retry budget exhausted before intent admission".into(),
                    ),
                    true,
                    None,
                )
                .await?;
            self.record_processed(
                &model.event_type,
                started.elapsed().as_millis() as u64,
                false,
            );
            return Ok(outcome);
        }
        let envelope = match Self::decode_envelope(model) {
            Ok(envelope) => envelope,
            Err(error) => {
                // A payload that cannot be decoded or no longer matches its
                // registered schema will never become dispatchable: send it
                // straight to the DLQ instead of burning the retry budget.
                tracing::warn!(
                    event_id = %event_id,
                    error = %error,
                    "Outbox event payload is invalid"
                );
                let outcome = self.mark_failed_attempt(model, error, true, None).await?;
                self.record_processed(
                    &model.event_type,
                    started.elapsed().as_millis() as u64,
                    false,
                );
                return Ok(outcome);
            }
        };

        let publish_timeout = self.config.publish_timeout;
        // Renewal and decoding consume the lease too. Do not start an
        // external effect unless the configured timeout fits the budget.
        if started.elapsed()
            >= self
                .config
                .claim_ttl
                .saturating_sub(publish_timeout)
                .saturating_sub(Duration::from_millis(1))
        {
            self.release_unpublished_claim(model, None).await?;
            return Err(Error::External(format!(
                "outbox event {event_id} dispatch lease budget exhausted before publication"
            )));
        }
        let attempt_id = match self.begin_dispatch_attempt(model).await? {
            AttemptAdmission::Ready(id) => id,
            AttemptAdmission::BudgetExhausted => {
                self.release_unpublished_claim(model, None).await?;
                return Err(Error::External(format!(
                    "outbox event {event_id} dispatch lease budget exhausted before intent"
                )));
            }
            AttemptAdmission::RouteConflict => {
                // The persisted route cannot be rebound by retrying. No
                // dispatch intent exists, so a charged pending retry would
                // also violate the database event-state guard. Quarantine
                // immediately and preserve the route/checkpoint for recovery.
                let outcome = self
                    .mark_failed_attempt(
                        model,
                        Error::Validation(
                            "outbox delivery route changed; reconcile event before replay".into(),
                        ),
                        true,
                        None,
                    )
                    .await?;
                self.record_processed(
                    &model.event_type,
                    started.elapsed().as_millis() as u64,
                    false,
                );
                return Ok(outcome);
            }
        };
        // Journal admission itself consumes time. Do not start the target if
        // the durable intent commit used the remaining monotonic lease budget.
        if started.elapsed()
            >= self
                .config
                .claim_ttl
                .saturating_sub(publish_timeout)
                .saturating_sub(Duration::from_millis(1))
        {
            self.release_unpublished_claim(model, Some(attempt_id))
                .await?;
            return Err(Error::External(format!(
                "outbox event {event_id} dispatch lease budget exhausted after intent"
            )));
        }
        let deadline = (Instant::now() + publish_timeout)
            .min(started + self.config.claim_ttl - Duration::from_millis(1));
        let scope = DeliveryScope {
            relay: self.clone(),
            model: model.clone(),
            attempt_id,
            deadline,
        };
        let fence = Arc::new(scope.clone());
        let mut target_started = false;
        let publish_result = DELIVERY_SCOPE
            .scope(scope, async {
                tokio::time::timeout_at(
                    tokio::time::Instant::from_std(deadline),
                    with_event_dispatch_fence(fence.clone(), async {
                        fence.check(&event_id.to_string()).await?;
                        target_started = true;
                        match envelope {
                            RelayEnvelope::Root(envelope) => self.target.publish(envelope).await,
                            RelayEnvelope::Contract(envelope) => {
                                self.target.publish_contract(envelope).await
                            }
                        }
                    }),
                )
                .await
            })
            .await;
        let publish_result = match publish_result {
            Ok(result) => result,
            Err(_elapsed) => Err(Error::External(format!(
                "outbox dispatch outcome unconfirmed after timeout ({} ms); retry may redeliver",
                publish_timeout.as_millis()
            ))),
        };
        if !target_started {
            // The target future was never entered. The open intent is
            // proven not_started, even if the preflight itself timed out.
            self.release_unpublished_claim(model, Some(attempt_id))
                .await?;
            return Err(publish_result.err().unwrap_or_else(|| {
                Error::External("outbox dispatch target was not invoked".into())
            }));
        }
        let elapsed_ms = started.elapsed().as_millis() as u64;

        match publish_result {
            Ok(()) => {
                self.mark_dispatched(model, attempt_id).await?;
                tracing::info!(event_id = %event_id, latency_ms = elapsed_ms, "Outbox event dispatched");
                self.record_processed(&model.event_type, elapsed_ms, true);
                Ok(DispatchOutcome::Succeeded)
            }
            Err(err) => {
                tracing::warn!(event_id = %event_id, error = %err, "Outbox target returned an error; checking durable outcome");
                // A timeout or error can race the checkpoint commit itself.
                // Do not charge a retry if exact broker-only evidence proves
                // this attempt already completed its entire delivery obligation.
                let outcome = self
                    .recover_or_settle_attempt(model, Some((attempt_id, err)))
                    .await?
                    .ok_or_else(|| {
                        Error::External("outbox failed publication lost its dispatch intent".into())
                    })?;
                self.record_processed(
                    &model.event_type,
                    started.elapsed().as_millis() as u64,
                    matches!(&outcome, DispatchOutcome::Succeeded),
                );
                Ok(outcome)
            }
        }
    }

    /// Permanent dispatch failures (invalid envelope, unregistered schema,
    /// undecodable payload) cannot succeed on a later attempt and go to the
    /// DLQ immediately. Everything else (transport, database, timeouts) is
    /// treated as transient and follows the retry/backoff policy.
    pub(crate) fn decode_envelope(model: &entity::Model) -> Result<RelayEnvelope> {
        let envelope = match from_value::<ContractEventEnvelope>(model.payload.clone()) {
            Ok(envelope) => {
                envelope
                    .validate_registered_schema()
                    .map_err(|error| Error::Validation(error.to_string()))?;
                RelayEnvelope::Contract(envelope)
            }
            Err(contract_error) => match from_value::<EventEnvelope>(model.payload.clone()) {
                Ok(envelope) => {
                    envelope
                        .validate_registered_schema()
                        .map_err(|error| Error::Validation(error.to_string()))?;
                    RelayEnvelope::Root(envelope)
                }
                Err(root_error) => {
                    tracing::debug!(
                        contract_error = %contract_error,
                        root_error = %root_error,
                        "Outbox payload matched neither contract nor root envelope"
                    );
                    return Err(Error::Serialization(root_error));
                }
            },
        };

        let envelope_schema_version = i16::try_from(envelope.schema_version()).map_err(|_| {
            Error::Validation(format!(
                "outbox envelope schema version {} exceeds database SMALLINT range",
                envelope.schema_version()
            ))
        })?;
        let (id, tenant_id) = envelope.identity();
        if !model.matches_envelope_identity(id, tenant_id)
            || model.event_type != envelope.event_type()
            || model.schema_version != envelope_schema_version
        {
            return Err(Error::Validation(format!(
                "outbox row identity, tenant or schema metadata does not match envelope: row=`{}`/{} envelope=`{}`/{}",
                model.event_type,
                model.schema_version,
                envelope.event_type(),
                envelope.schema_version()
            )));
        }
        Ok(envelope)
    }

    fn record_processed(&self, event_type: &str, elapsed_ms: u64, succeeded: bool) {
        // Percentile-capable histogram in telemetry; the cumulative
        // `latency_ms_total` counter stays for cheap average derivation.
        rustok_telemetry::metrics::record_event_dispatch_latency_ms(
            "outbox_relay",
            event_type,
            elapsed_ms as f64,
        );
        self.metrics
            .latency_ms_total
            .fetch_add(elapsed_ms, Ordering::Relaxed);
        self.metrics.processed_total.fetch_add(1, Ordering::Relaxed);
        if succeeded {
            self.metrics.success_total.fetch_add(1, Ordering::Relaxed);
        } else {
            self.metrics.failure_total.fetch_add(1, Ordering::Relaxed);
        }
    }

    // Event row -> open attempt -> checkpoint. Never hold these locks across transport I/O.
    async fn lock_current_claim(
        &self,
        txn: &DatabaseTransaction,
        model: &entity::Model,
    ) -> Result<()> {
        if model.claimed_by.is_none() || model.claimed_at.is_none() {
            return Err(Error::External("outbox dispatch has no claim".into()));
        }
        let query = entity::Entity::find_by_id(model.id)
            .filter(entity::Column::Status.eq(SysEventStatus::Pending))
            .filter(entity::Column::ClaimedBy.eq(model.claimed_by.clone()))
            .filter(entity::Column::ClaimedAt.eq(model.claimed_at));
        let current = match txn.get_database_backend() {
            DatabaseBackend::Postgres => {
                // The same helper admits subsequent event mutations. Reserve
                // their relation mode before the row lock, failing on DDL.
                txn.execute_unprepared("LOCK TABLE sys_events IN ROW EXCLUSIVE MODE NOWAIT")
                    .await?;
                query
                    .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
                    .one(txn)
                    .await?
            }
            DatabaseBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE sys_events SET retry_count = retry_count WHERE 1 = 0",
                )
                .await?;
                let fk = txn
                    .query_one_raw(Statement::from_string(
                        DatabaseBackend::Sqlite,
                        "PRAGMA foreign_keys",
                    ))
                    .await?
                    .ok_or_else(|| {
                        Error::External(
                            "outbox attempt accounting requires SQLite foreign keys".into(),
                        )
                    })?;
                if fk.try_get::<i64>("", "foreign_keys")? != 1 {
                    return Err(Error::External(
                        "outbox attempt accounting requires SQLite foreign keys".into(),
                    ));
                }
                query.one(txn).await?
            }
            _ => {
                return Err(Error::Validation(
                    "unsupported outbox dispatch backend".into(),
                ));
            }
        };
        if current.as_ref() != Some(model) {
            return Err(Error::External(format!(
                "outbox event {} claim snapshot changed",
                model.id
            )));
        }
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            // A direct SQL writer can already own a child row or maintenance
            // fence. Refuse contention instead of waiting with the event locked.
            txn.execute_unprepared(
                "LOCK TABLE outbox_dispatch_attempts, outbox_delivery_checkpoints, outbox_attempt_settlements, outbox_primary_attempts IN ROW EXCLUSIVE MODE NOWAIT",
            ).await?;
            let _ = attempts::Entity::find()
                .filter(attempts::Column::EventId.eq(model.id))
                .filter(attempts::Column::State.eq(attempts::OPEN))
                .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
                .one(txn)
                .await?;
            let _ = checkpoints::Entity::find_by_id(model.id)
                .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
                .one(txn)
                .await?;
            txn.execute_unprepared(
                "LOCK TABLE outbox_temporal_clock, outbox_execution_policy IN ACCESS SHARE MODE NOWAIT",
            )
            .await?;
        }
        Ok(())
    }

    fn claim_token(model: &entity::Model) -> Result<&str> {
        model
            .claimed_by
            .as_deref()
            .ok_or_else(|| Error::External("missing outbox claim token".into()))
    }

    // Affected-row counts do not detect an UPDATE rewritten by a trigger.
    async fn verify_event_state(txn: &DatabaseTransaction, expected: &entity::Model) -> Result<()> {
        let saved = entity::Entity::find_by_id(expected.id).one(txn).await?;
        if saved.as_ref() != Some(expected) {
            return Err(Error::External(format!(
                "outbox event {} transition readback mismatch",
                expected.id
            )));
        }
        Ok(())
    }

    async fn bind_delivery_route(
        &self,
        txn: &DatabaseTransaction,
        model: &entity::Model,
    ) -> Result<bool> {
        if let Some(row) = checkpoints::Entity::find_by_id(model.id).one(txn).await? {
            if row.route_key != self.delivery_route {
                return Ok(false);
            }
        } else {
            let affected = checkpoints::Entity::insert(checkpoints::ActiveModel {
                event_id: Set(model.id),
                route_key: Set(self.delivery_route.clone()),
                local_required: Set(None),
                primary_confirmed_at: Set(None),
            })
            .exec_without_returning(txn)
            .await?;
            if affected != 1 {
                return Err(Error::External(
                    "outbox delivery route checkpoint was not inserted".into(),
                ));
            }
            let saved = checkpoints::Entity::find_by_id(model.id)
                .one(txn)
                .await?
                .ok_or_else(|| {
                    Error::External("outbox delivery route checkpoint readback failed".into())
                })?;
            if saved.route_key != self.delivery_route
                || saved.local_required.is_some()
                || saved.primary_confirmed_at.is_some()
            {
                return Err(Error::External(
                    "outbox delivery route checkpoint was altered during admission".into(),
                ));
            }
        }
        Ok(true)
    }

    async fn lock_delivery_scope(
        &self,
        txn: &DatabaseTransaction,
        scope: &DeliveryScope,
    ) -> Result<(DateTime<Utc>, attempts::Model)> {
        self.lock_current_claim(txn, &scope.model).await?;
        let now = rustok_outbox_storage::database_now(txn).await?;
        let claimed_at = scope
            .model
            .claimed_at
            .ok_or_else(|| Error::External("missing outbox claim timestamp".into()))?;
        let ttl = chrono::Duration::from_std(self.config.claim_ttl)
            .map_err(|_| Error::Validation("outbox lease duration out of range".into()))?;
        if now < claimed_at || now.signed_duration_since(claimed_at) >= ttl {
            return Err(Error::External("outbox fanout lease expired".into()));
        }
        let open = attempts::Entity::find_by_id(scope.attempt_id)
            .filter(attempts::Column::EventId.eq(scope.model.id))
            .filter(
                attempts::Column::ClaimToken.eq(scope
                    .model
                    .claimed_by
                    .clone()
                    .ok_or_else(|| Error::External("missing claim token".into()))?),
            )
            .filter(attempts::Column::State.eq(attempts::OPEN))
            .one(txn)
            .await?;
        let open = open.ok_or_else(|| {
            Error::External("outbox fanout dispatch intent is no longer open".into())
        })?;
        if open.started_at < claimed_at || open.started_at > now || open.finished_at.is_some() {
            return Err(Error::External(
                "outbox dispatch intent timestamp is inconsistent with live claim".into(),
            ));
        }
        Ok((now, open))
    }

    async fn verify_attempt_snapshot(
        txn: &DatabaseTransaction,
        expected: &attempts::Model,
    ) -> Result<()> {
        if attempts::Entity::find_by_id(expected.id)
            .one(txn)
            .await?
            .as_ref()
            != Some(expected)
        {
            return Err(Error::External(format!(
                "outbox event {} attempt snapshot changed",
                expected.event_id
            )));
        }
        Ok(())
    }

    // Capture the exact open intent (or its absence) before any parent
    // mutation can fire a trigger that rewrites the child.
    async fn capture_settlement_attempt(
        txn: &DatabaseTransaction,
        event_id: Uuid,
        authority: Option<(Uuid, &str)>,
    ) -> Result<Option<attempts::Model>> {
        let open = attempts::Entity::find()
            .filter(attempts::Column::EventId.eq(event_id))
            .filter(attempts::Column::State.eq(attempts::OPEN))
            .one(txn)
            .await?;
        match (authority, open) {
            (None, None) => Ok(None),
            (Some((id, token)), Some(open))
                if open.id == id && open.claim_token == token && open.finished_at.is_none() =>
            {
                Ok(Some(open))
            }
            _ => Err(Error::External(format!(
                "outbox event {event_id} settlement intent authority mismatch"
            ))),
        }
    }

    async fn primary_attempt_identity(
        txn: &DatabaseTransaction,
        event_id: Uuid,
    ) -> Result<Option<(Uuid, bool)>> {
        let backend = txn.get_database_backend();
        let sql = match backend {
            DatabaseBackend::Postgres => {
                "SELECT attempt_id, legacy_inferred FROM outbox_primary_attempts WHERE event_id = $1"
            }
            DatabaseBackend::Sqlite => {
                "SELECT attempt_id, legacy_inferred FROM outbox_primary_attempts WHERE event_id = ?"
            }
            _ => {
                return Err(Error::Validation(
                    "unsupported outbox primary attempt backend".into(),
                ));
            }
        };
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                sql,
                [event_id.into()],
            ))
            .await?;
        match row {
            Some(row) => Ok(Some((
                row.try_get("", "attempt_id")?,
                row.try_get("", "legacy_inferred")?,
            ))),
            None => Ok(None),
        }
    }

    async fn verify_primary_attempt_identity(
        txn: &DatabaseTransaction,
        event_id: Uuid,
        confirmed_at: Option<DateTime<Utc>>,
        require_closed: bool,
    ) -> Result<Option<(Uuid, bool)>> {
        let identity = Self::primary_attempt_identity(txn, event_id).await?;
        match (confirmed_at, identity) {
            (None, None) => Ok(None),
            (Some(at), Some((id, inferred))) => {
                let attempt = attempts::Entity::find_by_id(id)
                    .one(txn)
                    .await?
                    .ok_or_else(|| {
                        Error::External("outbox primary attempt identity missing".into())
                    })?;
                let valid = attempt.event_id == event_id
                    && attempt.started_at <= at
                    && match attempt.state.as_str() {
                        attempts::OPEN => !require_closed && attempt.finished_at.is_none(),
                        attempts::CONFIRMED | attempts::UNCERTAIN => {
                            attempt.finished_at.is_some_and(|end| end >= at)
                        }
                        _ => false,
                    };
                if !valid {
                    return Err(Error::External(
                        "outbox primary confirmation is outside its exact attempt history".into(),
                    ));
                }
                Ok(Some((id, inferred)))
            }
            _ => Err(Error::External(
                "outbox primary confirmation identity mismatch".into(),
            )),
        }
    }

    async fn prepare_primary(
        &self,
        scope: &DeliveryScope,
        local_required: bool,
        checkpoint_enabled: bool,
    ) -> Result<bool> {
        if checkpoint_enabled {
            validate_checkpoint_delivery_route(&self.delivery_route)?;
        }
        if self.broker_only_recovery.is_some() && (local_required || !checkpoint_enabled) {
            return Err(Error::Validation(
                "outbox broker-only delivery requires checkpointing and no local obligation".into(),
            ));
        }
        let txn = self.db.begin().await?;
        let (now, open_before) = self.lock_delivery_scope(&txn, scope).await?;
        let row = checkpoints::Entity::find_by_id(scope.model.id)
            .one(&txn)
            .await?
            .ok_or_else(|| Error::External("missing outbox delivery checkpoint".into()))?;
        if row.route_key != self.delivery_route
            || row.local_required.is_some_and(|old| old != local_required)
        {
            return Err(Error::Validation(
                "outbox fanout topology changed; reconcile event before retry".into(),
            ));
        }
        let primary_before = Self::verify_primary_attempt_identity(
            &txn,
            scope.model.id,
            row.primary_confirmed_at,
            false,
        )
        .await?;
        if row.local_required.is_none() {
            let result = checkpoints::Entity::update_many()
                .filter(checkpoints::Column::EventId.eq(scope.model.id))
                .filter(checkpoints::Column::LocalRequired.is_null())
                .set(checkpoints::ActiveModel {
                    local_required: Set(Some(local_required)),
                    ..Default::default()
                })
                .exec(&txn)
                .await?;
            self.ensure_claim_owned(scope.model.id, result.rows_affected)?;
        }
        // A confirmed primary is durable evidence. A misconfigured wrapper
        // must not bypass that evidence by disabling checkpointing on retry.
        if !checkpoint_enabled && row.primary_confirmed_at.is_some() {
            return Err(Error::Validation(
                "outbox primary checkpoint cannot be disabled after confirmation".into(),
            ));
        }
        if row
            .primary_confirmed_at
            .is_some_and(|at| at < scope.model.created_at || at > now)
        {
            return Err(Error::External(
                "outbox primary confirmation is outside event lifetime".into(),
            ));
        }
        if Self::verify_primary_attempt_identity(
            &txn,
            scope.model.id,
            row.primary_confirmed_at,
            false,
        )
        .await?
            != primary_before
        {
            return Err(Error::External(
                "outbox primary attribution changed during topology admission".into(),
            ));
        }
        let skip = row.primary_confirmed_at.is_some();
        let mut expected = row;
        expected.local_required = Some(local_required);
        let saved = checkpoints::Entity::find_by_id(scope.model.id)
            .one(&txn)
            .await?;
        if saved.as_ref() != Some(&expected) {
            return Err(Error::External(
                "outbox fanout topology readback mismatch".into(),
            ));
        }
        Self::verify_event_state(&txn, &scope.model).await?;
        Self::verify_attempt_snapshot(&txn, &open_before).await?;
        txn.commit().await?;
        Ok(skip)
    }

    async fn confirm_primary(&self, scope: &DeliveryScope) -> Result<()> {
        let txn = self.db.begin().await?;
        let (now, open_before) = self.lock_delivery_scope(&txn, scope).await?;
        let mut expected = checkpoints::Entity::find_by_id(scope.model.id)
            .one(&txn)
            .await?
            .ok_or_else(|| Error::External("missing outbox delivery checkpoint".into()))?;
        Self::verify_primary_attempt_identity(
            &txn,
            scope.model.id,
            expected.primary_confirmed_at,
            false,
        )
        .await?;
        let result = checkpoints::Entity::update_many()
            .filter(checkpoints::Column::EventId.eq(scope.model.id))
            .filter(checkpoints::Column::RouteKey.eq(self.delivery_route.clone()))
            .filter(checkpoints::Column::LocalRequired.is_not_null())
            .filter(checkpoints::Column::PrimaryConfirmedAt.is_null())
            .set(checkpoints::ActiveModel {
                primary_confirmed_at: Set(Some(now)),
                ..Default::default()
            })
            .exec(&txn)
            .await?;
        self.ensure_claim_owned(scope.model.id, result.rows_affected)?;
        expected.primary_confirmed_at = Some(now);
        let saved = checkpoints::Entity::find_by_id(scope.model.id)
            .one(&txn)
            .await?;
        if saved.as_ref() != Some(&expected) {
            return Err(Error::External(
                "outbox primary confirmation readback mismatch".into(),
            ));
        }
        if Self::verify_primary_attempt_identity(&txn, scope.model.id, Some(now), false).await?
            != Some((scope.attempt_id, false))
        {
            return Err(Error::External(
                "outbox primary confirmation captured the wrong dispatch attempt".into(),
            ));
        }
        Self::verify_event_state(&txn, &scope.model).await?;
        Self::verify_attempt_snapshot(&txn, &open_before).await?;
        txn.commit().await?;
        Ok(())
    }

    async fn begin_dispatch_attempt(&self, model: &entity::Model) -> Result<AttemptAdmission> {
        let txn = self.db.begin().await?;
        self.lock_current_claim(&txn, model).await?;
        let now = rustok_outbox_storage::database_now(&txn).await?;
        let claimed_at = model
            .claimed_at
            .ok_or_else(|| Error::External("missing outbox claim timestamp".into()))?;
        let budget = chrono::Duration::from_std(
            self.config
                .claim_ttl
                .saturating_sub(self.config.publish_timeout)
                .saturating_sub(Duration::from_millis(1)),
        )
        .map_err(|_| Error::Validation("outbox dispatch budget out of range".into()))?;
        if now < claimed_at || now.signed_duration_since(claimed_at) >= budget {
            txn.rollback().await?;
            return Ok(AttemptAdmission::BudgetExhausted);
        }
        Self::capture_settlement_attempt(&txn, model.id, None).await?;
        let before = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
        let primary_before = Self::verify_primary_attempt_identity(
            &txn,
            model.id,
            before.as_ref().and_then(|c| c.primary_confirmed_at),
            true,
        )
        .await?;
        if !self.bind_delivery_route(&txn, model).await? {
            txn.rollback().await?;
            return Ok(AttemptAdmission::RouteConflict);
        }
        let expected_checkpoint = checkpoints::Entity::find_by_id(model.id)
            .one(&txn)
            .await?
            .ok_or_else(|| {
                Error::External("missing outbox checkpoint after route admission".into())
            })?;
        let id = Uuid::new_v4();
        let token = model
            .claimed_by
            .clone()
            .ok_or_else(|| Error::External("missing outbox claim token".into()))?;
        let affected = attempts::Entity::insert(attempts::ActiveModel {
            id: Set(id),
            event_id: Set(model.id),
            claim_token: Set(token.clone()),
            started_at: Set(now),
            finished_at: Set(None),
            state: Set(attempts::OPEN.into()),
        })
        .exec_without_returning(&txn)
        .await?;
        if affected != 1 {
            return Err(Error::External(
                "outbox dispatch intent was not inserted".into(),
            ));
        }
        let saved = attempts::Entity::find_by_id(id)
            .one(&txn)
            .await?
            .ok_or_else(|| Error::External("outbox dispatch intent readback failed".into()))?;
        if saved.event_id != model.id
            || saved.claim_token != token
            || saved.started_at != now
            || saved.finished_at.is_some()
            || saved.state != attempts::OPEN
        {
            return Err(Error::External(
                "outbox dispatch intent was altered during admission".into(),
            ));
        }
        // An intent insert can fire triggers that alter its parent or route.
        // Admit transport I/O only after the entire write set is verified.
        Self::verify_event_state(&txn, model).await?;
        let checkpoint = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
        if checkpoint.as_ref() != Some(&expected_checkpoint)
            || Self::verify_primary_attempt_identity(
                &txn,
                model.id,
                checkpoint.as_ref().and_then(|c| c.primary_confirmed_at),
                true,
            )
            .await?
                != primary_before
        {
            return Err(Error::External(
                "outbox checkpoint changed during dispatch intent admission".into(),
            ));
        }
        txn.commit().await?;
        Ok(AttemptAdmission::Ready(id))
    }

    async fn verify_no_open_attempt(txn: &DatabaseTransaction, event_id: Uuid) -> Result<()> {
        if attempts::Entity::find()
            .filter(attempts::Column::EventId.eq(event_id))
            .filter(attempts::Column::State.eq(attempts::OPEN))
            .one(txn)
            .await?
            .is_some()
        {
            return Err(Error::External(format!(
                "outbox event {event_id} settlement left an open dispatch attempt"
            )));
        }
        Ok(())
    }

    async fn finish_dispatch_attempt(
        &self,
        txn: &DatabaseTransaction,
        mut expected: attempts::Model,
        state: &str,
        now: DateTime<Utc>,
    ) -> Result<()> {
        let event_id = expected.event_id;
        let attempt_id = expected.id;
        // The parent transition has already captured its settlement effect.
        // Compare with the pre-transition intent, not a fresh baseline.
        Self::verify_attempt_snapshot(txn, &expected).await?;
        let result = attempts::Entity::update_many()
            .filter(attempts::Column::Id.eq(attempt_id))
            .filter(attempts::Column::EventId.eq(event_id))
            .filter(attempts::Column::ClaimToken.eq(expected.claim_token.clone()))
            .filter(attempts::Column::State.eq(attempts::OPEN))
            .filter(attempts::Column::FinishedAt.is_null())
            .filter(attempts::Column::StartedAt.lte(now))
            .set(attempts::ActiveModel {
                state: Set(state.to_owned()),
                finished_at: Set(Some(now)),
                ..Default::default()
            })
            .exec(txn)
            .await?;
        if result.rows_affected != 1 {
            return Err(Error::External(format!(
                "outbox event {event_id} open dispatch attempt was lost"
            )));
        }
        expected.state = state.to_owned();
        expected.finished_at = Some(now);
        let saved = attempts::Entity::find_by_id(attempt_id).one(txn).await?;
        if saved.as_ref() != Some(&expected) {
            return Err(Error::External(format!(
                "outbox event {event_id} attempt outcome readback mismatch"
            )));
        }
        let backend = txn.get_database_backend();
        let sql = match backend {
            DatabaseBackend::Postgres => {
                "SELECT expected_state FROM outbox_attempt_settlements WHERE attempt_id = $1 AND event_id = $2"
            }
            DatabaseBackend::Sqlite => {
                "SELECT expected_state FROM outbox_attempt_settlements WHERE attempt_id = ? AND event_id = ?"
            }
            _ => {
                return Err(Error::Validation(
                    "unsupported outbox attempt accounting backend".into(),
                ));
            }
        };
        let recorded = txn
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                sql,
                [attempt_id.into(), event_id.into()],
            ))
            .await?
            .ok_or_else(|| {
                Error::External(format!("outbox event {event_id} settlement record missing"))
            })?;
        if recorded.try_get::<String>("", "expected_state")? != state {
            return Err(Error::External(format!(
                "outbox event {event_id} settlement record mismatch"
            )));
        }
        let confirmed_at = checkpoints::Entity::find_by_id(event_id)
            .one(txn)
            .await?
            .and_then(|checkpoint| checkpoint.primary_confirmed_at);
        Self::verify_primary_attempt_identity(txn, event_id, confirmed_at, true).await?;
        Ok(())
    }

    async fn recover_interrupted_attempt(
        &self,
        model: &entity::Model,
    ) -> Result<Option<DispatchOutcome>> {
        self.recover_or_settle_attempt(model, None).await
    }

    // Both interrupted intents and current target failures are ambiguous
    // unless an explicit broker-only target has committed acceptance from
    // that exact intent and revalidates the live route. Generic targets and
    // fanout keep the conservative retry path.
    async fn recover_or_settle_attempt(
        &self,
        model: &entity::Model,
        current_failure: Option<(Uuid, Error)>,
    ) -> Result<Option<DispatchOutcome>> {
        let txn = self.db.begin().await?;
        self.lock_current_claim(&txn, model).await?;
        let Some(open) = attempts::Entity::find()
            .filter(attempts::Column::EventId.eq(model.id))
            .filter(attempts::Column::State.eq(attempts::OPEN))
            .one(&txn)
            .await?
        else {
            if current_failure.is_some() {
                return Err(Error::External(
                    "outbox failed publication lost its dispatch intent".into(),
                ));
            }
            txn.commit().await?;
            return Ok(None);
        };
        let current_token = Self::claim_token(model)?;
        match &current_failure {
            Some((id, _)) if open.id != *id || open.claim_token != current_token => {
                return Err(Error::External(
                    "outbox failed publication intent authority mismatch".into(),
                ));
            }
            None if open.claim_token == current_token => {
                return Err(Error::External(
                    "current outbox claim already has an open dispatch attempt".into(),
                ));
            }
            _ => {}
        }
        if let Some(verifier) = &self.broker_only_recovery {
            let checkpoint = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
            let identity = Self::verify_primary_attempt_identity(
                &txn,
                model.id,
                checkpoint.as_ref().and_then(|c| c.primary_confirmed_at),
                false,
            )
            .await?;
            let claimed_at = model
                .claimed_at
                .ok_or_else(|| Error::External("missing recovery claim timestamp".into()))?;
            let observed_at = rustok_outbox_storage::database_now(&txn).await?;
            // An old intent must have confirmed before reclaim. A current
            // failed publication may have confirmed after this claim began.
            let evidence_upper = if current_failure.is_some() {
                observed_at
            } else {
                claimed_at
            };
            if let Some(checkpoint) = checkpoint.filter(|c| {
                identity == Some((open.id, false))
                    && c.route_key == self.delivery_route
                    && c.local_required == Some(false)
                    && c.primary_confirmed_at.is_some_and(|at| {
                        at >= model.created_at
                            && at >= open.started_at
                            && at <= evidence_upper
                            && (current_failure.is_none() || open.started_at >= claimed_at)
                    })
            }) {
                let ttl = chrono::Duration::from_std(self.config.claim_ttl).map_err(|_| {
                    Error::Validation("outbox recovery lease duration out of range".into())
                })?;
                if observed_at < claimed_at || observed_at.signed_duration_since(claimed_at) >= ttl
                {
                    return Err(Error::External(
                        "outbox broker recovery claim expired".into(),
                    ));
                }
                let remaining = (ttl - observed_at.signed_duration_since(claimed_at))
                    .to_std()
                    .map_err(|_| {
                        Error::External("outbox broker recovery lease budget exhausted".into())
                    })?;
                let deadline = Instant::now() + remaining.min(self.config.publish_timeout);
                // Route verification may perform network I/O. Release all
                // SQL locks, then reacquire and compare the entire evidence.
                // A refusal or timeout leaves the open intent recoverable.
                txn.commit().await?;
                tokio::time::timeout_at(
                    tokio::time::Instant::from_std(deadline),
                    verifier.verify_recovery_route(&self.delivery_route),
                )
                .await
                .map_err(|_| {
                    Error::External("outbox broker recovery route verification timed out".into())
                })??;
                let txn = self.db.begin().await?;
                self.lock_current_claim(&txn, model).await?;
                let now = rustok_outbox_storage::database_now(&txn).await?;
                if now < claimed_at
                    || now.signed_duration_since(claimed_at) >= ttl
                    || attempts::Entity::find_by_id(open.id)
                        .one(&txn)
                        .await?
                        .as_ref()
                        != Some(&open)
                    || checkpoints::Entity::find_by_id(model.id)
                        .one(&txn)
                        .await?
                        .as_ref()
                        != Some(&checkpoint)
                    || Self::primary_attempt_identity(&txn, model.id).await? != identity
                {
                    return Err(Error::External(
                        "outbox broker recovery authority changed".into(),
                    ));
                }
                self.mark_dispatched_locked(txn, model, open.id, &open.claim_token)
                    .await?;
                return Ok(Some(DispatchOutcome::Succeeded));
            }
        }
        let error = match current_failure {
            Some((_, error)) => error,
            None => Error::External(
                "outbox previous dispatch outcome unconfirmed after claim recovery; retry may redeliver"
                    .into(),
            ),
        };
        self.mark_failed_attempt_locked(
            txn,
            model,
            error,
            false,
            Some((open.id, open.claim_token.as_str())),
        )
        .await
        .map(Some)
    }

    // No broker effect has started, so this exact claim can be released
    // without incrementing the delivery retry budget.
    async fn release_unpublished_claim(
        &self,
        model: &entity::Model,
        attempt: Option<Uuid>,
    ) -> Result<()> {
        let txn = self.db.begin().await?;
        self.lock_current_claim(&txn, model).await?;
        let authority = match attempt {
            Some(id) => Some((id, Self::claim_token(model)?)),
            None => None,
        };
        let open_before = Self::capture_settlement_attempt(&txn, model.id, authority).await?;
        let checkpoint_before = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
        let primary_before = Self::verify_primary_attempt_identity(
            &txn,
            model.id,
            checkpoint_before
                .as_ref()
                .and_then(|c| c.primary_confirmed_at),
            false,
        )
        .await?;
        let result = entity::Entity::update_many()
            .filter(entity::Column::Id.eq(model.id))
            .filter(entity::Column::Status.eq(SysEventStatus::Pending))
            .filter(entity::Column::ClaimedBy.eq(model.claimed_by.clone()))
            .filter(entity::Column::ClaimedAt.eq(model.claimed_at))
            .set(entity::ActiveModel {
                claimed_by: Set(None),
                claimed_at: Set(None),
                ..Default::default()
            })
            .exec(&txn)
            .await?;
        self.ensure_claim_owned(model.id, result.rows_affected)?;
        if let Some(open) = open_before {
            let now = rustok_outbox_storage::database_now(&txn).await?;
            self.finish_dispatch_attempt(&txn, open, attempts::NOT_STARTED, now)
                .await?;
        }
        let mut expected = model.clone();
        expected.claimed_by = None;
        expected.claimed_at = None;
        Self::verify_event_state(&txn, &expected).await?;
        // A pre-call release must preserve the route and any confirmation
        // inherited from an earlier attempt, including checkpoint absence.
        let checkpoint_after = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
        if checkpoint_after != checkpoint_before
            || Self::verify_primary_attempt_identity(
                &txn,
                model.id,
                checkpoint_after
                    .as_ref()
                    .and_then(|c| c.primary_confirmed_at),
                true,
            )
            .await?
                != primary_before
        {
            return Err(Error::External(
                "outbox checkpoint changed during unpublished claim release".into(),
            ));
        }
        Self::verify_no_open_attempt(&txn, model.id).await?;
        txn.commit().await?;
        Ok(())
    }

    async fn mark_dispatched(&self, model: &entity::Model, attempt: Uuid) -> Result<()> {
        let txn = self.db.begin().await?;
        self.lock_current_claim(&txn, model).await?;
        self.mark_dispatched_locked(txn, model, attempt, Self::claim_token(model)?)
            .await
    }

    // Only the normal current attempt or a revalidated broker-only recovery
    // may use this settlement. The abandoned intent retains its own token.
    async fn mark_dispatched_locked(
        &self,
        txn: DatabaseTransaction,
        model: &entity::Model,
        attempt: Uuid,
        attempt_token: &str,
    ) -> Result<()> {
        let open_before =
            Self::capture_settlement_attempt(&txn, model.id, Some((attempt, attempt_token)))
                .await?
                .ok_or_else(|| {
                    Error::External("outbox dispatch settlement requires an open intent".into())
                })?;
        let checkpoint_before = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
        let primary_before = Self::verify_primary_attempt_identity(
            &txn,
            model.id,
            checkpoint_before
                .as_ref()
                .and_then(|c| c.primary_confirmed_at),
            false,
        )
        .await?;
        let now = rustok_outbox_storage::database_now(&txn).await?;
        // A broker-only target's Ok(()) is not an alternative to its
        // durable acceptance contract. The exact current attempt or a
        // validated prior closed attempt must own the persisted evidence.
        // On refusal leave the open intent recoverable, just as on a
        // failed SQL ACK. Generic/fanout targets retain their own contract.
        if self.broker_only_recovery.is_some()
            && (primary_before.is_none()
                || !checkpoint_before.as_ref().is_some_and(|checkpoint| {
                    checkpoint.route_key == self.delivery_route
                        && checkpoint.local_required == Some(false)
                        && checkpoint
                            .primary_confirmed_at
                            .is_some_and(|at| at >= model.created_at && at <= now)
                }))
        {
            return Err(Error::External(
                "outbox broker-only success lacks durable primary acceptance".into(),
            ));
        }
        let result = entity::Entity::update_many()
            .filter(entity::Column::Id.eq(model.id))
            .filter(entity::Column::Status.eq(SysEventStatus::Pending))
            .filter(entity::Column::ClaimedBy.eq(model.claimed_by.clone()))
            .filter(entity::Column::ClaimedAt.eq(model.claimed_at))
            .set(entity::ActiveModel {
                status: Set(SysEventStatus::Dispatched),
                dispatched_at: Set(Some(now)),
                claimed_by: Set(None),
                claimed_at: Set(None),
                last_error: Set(None),
                next_attempt_at: Set(None),
                ..Default::default()
            })
            .exec(&txn)
            .await?;
        self.ensure_claim_owned(model.id, result.rows_affected)?;
        self.finish_dispatch_attempt(&txn, open_before, attempts::CONFIRMED, now)
            .await?;
        let mut expected = model.clone();
        expected.status = SysEventStatus::Dispatched;
        expected.dispatched_at = Some(now);
        expected.claimed_by = None;
        expected.claimed_at = None;
        expected.last_error = None;
        expected.next_attempt_at = None;
        Self::verify_event_state(&txn, &expected).await?;
        let checkpoint_after = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
        if checkpoint_after != checkpoint_before
            || Self::verify_primary_attempt_identity(
                &txn,
                model.id,
                checkpoint_after
                    .as_ref()
                    .and_then(|c| c.primary_confirmed_at),
                true,
            )
            .await?
                != primary_before
        {
            return Err(Error::External(
                "outbox checkpoint changed during dispatch settlement".into(),
            ));
        }
        Self::verify_no_open_attempt(&txn, model.id).await?;
        txn.commit().await?;
        Ok(())
    }

    async fn mark_failed_attempt(
        &self,
        model: &entity::Model,
        error: Error,
        terminal: bool,
        attempt: Option<(Uuid, &str)>,
    ) -> Result<DispatchOutcome> {
        let txn = self.db.begin().await?;
        self.lock_current_claim(&txn, model).await?;
        self.mark_failed_attempt_locked(txn, model, error, terminal, attempt)
            .await
    }

    // Only call with the exact event and its child rows already admitted.
    // Own the transaction so metrics are emitted only after durable settlement.
    async fn mark_failed_attempt_locked(
        &self,
        txn: DatabaseTransaction,
        model: &entity::Model,
        error: Error,
        terminal: bool,
        attempt: Option<(Uuid, &str)>,
    ) -> Result<DispatchOutcome> {
        let open_before = Self::capture_settlement_attempt(&txn, model.id, attempt).await?;
        let checkpoint_before = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
        let primary_before = Self::verify_primary_attempt_identity(
            &txn,
            model.id,
            checkpoint_before
                .as_ref()
                .and_then(|c| c.primary_confirmed_at),
            false,
        )
        .await?;
        let now = rustok_outbox_storage::database_now(&txn).await?;
        let retry_count = model.retry_count.saturating_add(1);
        let terminal = terminal || model.retry_count == i32::MAX;
        let moved_to_dlq = terminal || retry_count >= self.config.max_attempts;
        let status = if moved_to_dlq {
            SysEventStatus::Failed
        } else {
            SysEventStatus::Pending
        };

        let error_str = error.to_string();
        let last_error = if error_str.chars().count() > 2048 {
            error_str.chars().take(2048).collect::<String>()
        } else {
            error_str
        };

        let next_attempt_at = if moved_to_dlq {
            let result = entity::Entity::update_many()
                .filter(entity::Column::Id.eq(model.id))
                .filter(entity::Column::Status.eq(SysEventStatus::Pending))
                .filter(entity::Column::ClaimedBy.eq(model.claimed_by.clone()))
                .filter(entity::Column::ClaimedAt.eq(model.claimed_at))
                .set(entity::ActiveModel {
                    retry_count: Set(retry_count),
                    last_error: Set(Some(last_error.clone())),
                    claimed_by: Set(None),
                    claimed_at: Set(None),
                    status: Set(status.clone()),
                    next_attempt_at: Set(None),
                    ..Default::default()
                })
                .exec(&txn)
                .await?;
            self.ensure_claim_owned(model.id, result.rows_affected)?;
            None
        } else {
            let delay = self.jittered_backoff(retry_count, Uuid::new_v4().as_u128())?;
            Some(
                self.schedule_retry_locked(&txn, model, retry_count, &last_error, now, delay)
                    .await?,
            )
        };
        if let Some(open) = open_before {
            self.finish_dispatch_attempt(&txn, open, attempts::UNCERTAIN, now)
                .await?;
        }
        let mut expected = model.clone();
        expected.retry_count = retry_count;
        expected.last_error = Some(last_error);
        expected.claimed_by = None;
        expected.claimed_at = None;
        expected.status = status;
        expected.next_attempt_at = next_attempt_at;
        Self::verify_event_state(&txn, &expected).await?;
        // Failure and crash recovery must not change durable primary evidence,
        // including the absence of a checkpoint for legacy attempts.
        let checkpoint_after = checkpoints::Entity::find_by_id(model.id).one(&txn).await?;
        if checkpoint_after != checkpoint_before
            || Self::verify_primary_attempt_identity(
                &txn,
                model.id,
                checkpoint_after
                    .as_ref()
                    .and_then(|c| c.primary_confirmed_at),
                true,
            )
            .await?
                != primary_before
        {
            return Err(Error::External(
                "outbox checkpoint changed during attempt failure settlement".into(),
            ));
        }
        Self::verify_no_open_attempt(&txn, model.id).await?;
        txn.commit().await?;

        if moved_to_dlq {
            tracing::error!(event_id = %model.id, retry_count, "Outbox event moved to DLQ (failed)");
            self.metrics.dlq_total.fetch_add(1, Ordering::Relaxed);
            Ok(DispatchOutcome::DeadLettered)
        } else {
            tracing::info!(
                event_id = %model.id,
                retry_count,
                next_attempt_at = ?next_attempt_at,
                "Outbox event scheduled for retry"
            );
            self.metrics.retry_total.fetch_add(1, Ordering::Relaxed);
            Ok(DispatchOutcome::Retried)
        }
    }

    fn ensure_claim_owned(&self, event_id: Uuid, rows_affected: u64) -> Result<()> {
        if rows_affected == 1 {
            Ok(())
        } else {
            Err(Error::External(format!(
                "outbox event {event_id} claim was lost before completion"
            )))
        }
    }

    // SQL chooses the scheduling instant in the exact UPDATE statement.
    // RETURNING provides the independently sampled anchor and written
    // deadline; the caller subsequently verifies the complete parent row.
    async fn schedule_retry_locked(
        &self,
        txn: &DatabaseTransaction,
        model: &entity::Model,
        retry_count: i32,
        last_error: &str,
        before: DateTime<Utc>,
        delay: chrono::Duration,
    ) -> Result<DateTime<Utc>> {
        let backend = txn.get_database_backend();
        let sql = match backend {
            DatabaseBackend::Postgres => {
                "UPDATE sys_events SET retry_count = $1, last_error = $2, next_attempt_at = date_trunc('milliseconds', statement_timestamp()) + $3::bigint * interval '1 millisecond', claimed_by = NULL, claimed_at = NULL WHERE id = $4 AND status = 'pending' AND claimed_by = $5 AND claimed_at = $6 RETURNING next_attempt_at, CAST(FLOOR(EXTRACT(EPOCH FROM statement_timestamp()) * 1000) AS BIGINT) AS anchor_ms"
            }
            DatabaseBackend::Sqlite => {
                "UPDATE sys_events SET retry_count = ?1, last_error = ?2, next_attempt_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', printf('+%.3f seconds', ?3 / 1000.0)), claimed_by = NULL, claimed_at = NULL WHERE id = ?4 AND status = 'pending' AND claimed_by = ?5 AND claimed_at = ?6 RETURNING next_attempt_at, CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER) AS anchor_ms"
            }
            _ => {
                return Err(Error::Validation(
                    "unsupported outbox retry scheduling backend".into(),
                ));
            }
        };
        let row = txn
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                sql,
                [
                    retry_count.into(),
                    last_error.to_owned().into(),
                    delay.num_milliseconds().into(),
                    model.id.into(),
                    model.claimed_by.clone().into(),
                    model.claimed_at.into(),
                ],
            ))
            .await?
            .ok_or_else(|| {
                Error::External(format!(
                    "outbox event {} retry schedule was not written",
                    model.id
                ))
            })?;
        let anchor_ms: i64 = row.try_get("", "anchor_ms")?;
        let anchor = DateTime::from_timestamp_millis(anchor_ms)
            .ok_or_else(|| Error::External("outbox retry scheduling anchor out of range".into()))?;
        let deadline: DateTime<Utc> = row.try_get("", "next_attempt_at")?;
        let after = rustok_outbox_storage::database_now(txn).await?;
        // SQLite rounds the statement clock to its millisecond precision;
        // the general clock observer floors the floating-point epoch.
        let upper =
            after
                .timestamp_millis()
                .saturating_add(if backend == DatabaseBackend::Sqlite {
                    1
                } else {
                    0
                });
        if anchor < before
            || anchor_ms > upper
            || anchor.checked_add_signed(delay) != Some(deadline)
        {
            return Err(Error::External(
                "outbox retry schedule readback mismatch".into(),
            ));
        }
        Ok(deadline)
    }

    // Equal jitter spreads a shared outage's retry traffic without exceeding
    // the configured exponential ceiling. SQL clock precision is one ms.
    fn jittered_backoff(&self, retry_count: i32, sample: u128) -> Result<chrono::Duration> {
        let ceiling = self
            .backoff_duration(retry_count)?
            .num_milliseconds()
            .max(1);
        let floor = (ceiling / 2).max(1);
        let span = (ceiling - floor + 1) as u128;
        Ok(chrono::Duration::milliseconds(
            floor + (sample % span) as i64,
        ))
    }

    fn backoff_duration(&self, retry_count: i32) -> Result<chrono::Duration> {
        let mut delay = self.config.backoff_base.min(self.config.backoff_max);
        for _ in 1..retry_count {
            if delay.is_zero() || delay >= self.config.backoff_max {
                break;
            }
            delay = delay.saturating_mul(2).min(self.config.backoff_max);
        }
        chrono::Duration::from_std(delay)
            .map_err(|_| Error::Validation("outbox retry backoff is out of range".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use sea_orm::{ActiveModelTrait, Database, EntityTrait, Set};
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    use rustok_core::events::{EventTransport, ReliabilityLevel};
    use rustok_events::MarketplaceListingEvent;

    use super::*;
    use crate::migration::SysEventsMigration;

    struct RejectUnexpectedPublish;

    #[async_trait]
    impl EventTransport for RejectUnexpectedPublish {
        async fn publish(&self, _envelope: EventEnvelope) -> Result<()> {
            Err(Error::External(
                "invalid payload must not reach transport".to_string(),
            ))
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::InMemory
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    #[derive(Default)]
    struct CountUnexpectedPublish(AtomicU64);

    #[async_trait]
    impl EventTransport for CountUnexpectedPublish {
        async fn publish(&self, _envelope: EventEnvelope) -> Result<()> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(Error::External("unexpected transport invocation".into()))
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::InMemory
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    struct CaptureContractPublish {
        event_types: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl EventTransport for CaptureContractPublish {
        async fn publish(&self, _envelope: EventEnvelope) -> Result<()> {
            Err(Error::External(
                "contract event must not use root publish".to_string(),
            ))
        }

        async fn publish_contract(&self, envelope: ContractEventEnvelope) -> Result<()> {
            self.event_types
                .lock()
                .expect("capture lock")
                .push(envelope.event_type().to_string());
            Ok(())
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::InMemory
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    async fn database() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("sys_events migration");
        db
    }

    #[tokio::test]
    async fn config_rejects_a_publish_timeout_that_outlives_the_claim_lease() {
        let relay = OutboxRelay::new(database().await, Arc::new(RejectUnexpectedPublish))
            .with_config(RelayConfig {
                claim_ttl: Duration::from_secs(10),
                publish_timeout: Duration::from_secs(10),
                ..RelayConfig::default()
            });
        assert!(relay.validate_config().is_err());

        let relay = relay.with_config(RelayConfig {
            claim_ttl: Duration::from_secs(10),
            publish_timeout: Duration::from_secs(5),
            ..RelayConfig::default()
        });
        assert!(relay.validate_config().is_ok());
    }

    #[test]
    fn relay_worker_identity_rejects_nul() {
        assert!(matches!(
            RelayConfig {
                worker_id: "relay\0worker".into(),
                ..RelayConfig::default()
            }
            .validate(),
            Err(Error::Validation(_))
        ));
    }

    #[tokio::test]
    async fn invalid_delivery_route_is_rejected_before_claiming_events() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();

        for route in [
            String::new(),
            " padded ".into(),
            "x".repeat(129),
            "route\0key".into(),
        ] {
            let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
                .with_delivery_route(route);
            assert!(matches!(
                relay.process_pending_once(None).await,
                Err(Error::Validation(_))
            ));
            assert!(matches!(relay.run().await, Err(Error::Validation(_))));
            let row = entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.status, SysEventStatus::Pending);
            assert!(row.claimed_by.is_none());
            assert!(row.claimed_at.is_none());
            assert_eq!(row.retry_count, 0);
            assert!(
                checkpoints::Entity::find_by_id(id)
                    .one(&db)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[tokio::test]
    async fn suppressed_dispatch_admission_never_invokes_transport() {
        for table in ["outbox_delivery_checkpoints", "outbox_dispatch_attempts"] {
            let db = database().await;
            let envelope = EventEnvelope::new(
                Uuid::new_v4(),
                None,
                rustok_events::DomainEvent::UserLoggedIn {
                    user_id: Uuid::new_v4(),
                },
            );
            let id = envelope.id;
            crate::OutboxTransport::new(db.clone())
                .publish(envelope)
                .await
                .unwrap();
            db.execute_unprepared(&format!(
                "CREATE TRIGGER suppress_admission BEFORE INSERT ON {table} BEGIN SELECT RAISE(IGNORE); END"
            )).await.unwrap();
            let transport = Arc::new(CountUnexpectedPublish::default());
            let relay = OutboxRelay::new(db.clone(), transport.clone());
            assert!(relay.process_pending_once(None).await.is_err(), "{table}");
            assert_eq!(transport.0.load(Ordering::Relaxed), 0, "{table}");
            let event = entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(event.status, SysEventStatus::Pending);
            assert_eq!(event.retry_count, 0);
            assert!(event.last_error.is_none());
            assert_eq!(relay.metrics().processed_total, 0);
            assert!(
                checkpoints::Entity::find_by_id(id)
                    .one(&db)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                attempts::Entity::find()
                    .filter(attempts::Column::EventId.eq(id))
                    .count(&db)
                    .await
                    .unwrap(),
                0
            );
        }
    }

    #[tokio::test]
    async fn dispatch_intent_cannot_admit_a_rewritten_checkpoint() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_admission_checkpoint AFTER INSERT ON outbox_dispatch_attempts
             BEGIN UPDATE outbox_delivery_checkpoints SET local_required = 1 WHERE event_id = NEW.event_id; END",
        ).await.unwrap();
        let transport = Arc::new(CountUnexpectedPublish::default());
        let relay = OutboxRelay::new(db.clone(), transport.clone());
        assert!(relay.process_pending_once(None).await.is_err());
        assert_eq!(transport.0.load(Ordering::Relaxed), 0);
        let event = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(event.status, SysEventStatus::Pending);
        assert_eq!(event.retry_count, 0);
        assert!(
            checkpoints::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            attempts::Entity::find()
                .filter(attempts::Column::EventId.eq(id))
                .count(&db)
                .await
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn execution_admission_is_rolled_back_with_the_caller_transaction() -> Result<()> {
        let db = database().await;
        let config = RelayConfig::default();
        let txn = db.begin().await?;
        config.verify_execution_admission_in_tx(&txn).await?;
        assert!(RelayConfig::read_execution_policy(&txn).await?.1.is_some());
        txn.rollback().await?;

        let txn = db.begin().await?;
        assert!(RelayConfig::read_execution_policy(&txn).await?.1.is_none());
        txn.commit().await?;
        config.verify_execution_admission(&db).await
    }

    #[tokio::test]
    async fn rewritten_execution_policy_binding_is_rolled_back() {
        let db = database().await;
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_execution_binding AFTER UPDATE OF claim_ttl_ms ON outbox_execution_policy
             WHEN OLD.claim_ttl_ms IS NULL AND NEW.claim_ttl_ms IS NOT NULL
             BEGIN UPDATE outbox_execution_policy SET claim_ttl_ms = NEW.claim_ttl_ms + 1 WHERE id = 1; END",
        ).await.unwrap();
        let config = RelayConfig::default();
        let error = config.verify_execution_admission(&db).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("execution policy binding readback mismatch")
        );
        let row = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT claim_ttl_ms FROM outbox_execution_policy WHERE id = 1",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<Option<i64>>("", "claim_ttl_ms").unwrap(),
            None
        );
        db.execute_unprepared("DROP TRIGGER rewrite_execution_binding")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_retry_binding AFTER UPDATE OF retry_max_attempts ON outbox_execution_policy
             WHEN OLD.retry_max_attempts IS NULL AND NEW.retry_max_attempts IS NOT NULL
             BEGIN UPDATE outbox_execution_policy SET retry_max_attempts = NEW.retry_max_attempts + 1 WHERE id = 1; END",
        ).await.unwrap();
        let error = config.verify_execution_admission(&db).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("execution policy binding readback mismatch")
        );
        let row = db.query_one_raw(Statement::from_string(DatabaseBackend::Sqlite,
            "SELECT claim_ttl_ms, retry_max_attempts, retry_backoff_base_ms, retry_backoff_max_ms FROM outbox_execution_policy WHERE id = 1",
        )).await.unwrap().unwrap();
        for column in [
            "claim_ttl_ms",
            "retry_max_attempts",
            "retry_backoff_base_ms",
            "retry_backoff_max_ms",
        ] {
            assert_eq!(row.try_get::<Option<i64>>("", column).unwrap(), None);
        }
        db.execute_unprepared("DROP TRIGGER rewrite_retry_binding")
            .await
            .unwrap();
        config.verify_execution_admission(&db).await.unwrap();
    }

    #[tokio::test]
    async fn fifo_admission_preserves_turns_and_expires_abandoned_waiters() {
        let db = database().await;
        let config = RelayConfig::default();
        config.verify_execution_admission(&db).await.unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        // Use the real clock for valid ticket writes; advance only the
        // cleanup observation to simulate abandonment without wall sleeps.
        let now = rustok_outbox_storage::database_now(&db)
            .await
            .unwrap()
            .timestamp_millis();
        let txn = db.begin().await.unwrap();
        config.lock_execution_policy(&txn, true).await.unwrap();
        crate::admission::reserve(&txn).await.unwrap();
        assert!(
            !crate::admission::request(&txn, a, now, true, 0)
                .await
                .unwrap()
                .admitted
        );
        assert!(
            !crate::admission::request(&txn, b, now, true, 0)
                .await
                .unwrap()
                .admitted
        );
        txn.commit().await.unwrap();

        let txn = db.begin().await.unwrap();
        config.lock_execution_policy(&txn, true).await.unwrap();
        crate::admission::reserve(&txn).await.unwrap();
        assert!(
            !crate::admission::request(&txn, b, now, true, 8)
                .await
                .unwrap()
                .admitted
        );
        assert!(
            !crate::admission::request(&txn, c, now, true, 8)
                .await
                .unwrap()
                .admitted
        );
        let turn = crate::admission::request(&txn, a, now, true, 8)
            .await
            .unwrap();
        assert!(turn.admitted && turn.contested);
        assert!(
            !crate::admission::request(&txn, a, now, true, 8)
                .await
                .unwrap()
                .admitted
        );
        let turn = crate::admission::request(&txn, b, now, true, 8)
            .await
            .unwrap();
        assert!(turn.admitted && turn.contested);
        // No-work withdrawal must not reserve a place in line.
        assert!(
            !crate::admission::request(&txn, a, now, false, 8)
                .await
                .unwrap()
                .admitted
        );
        txn.commit().await.unwrap();

        let txn = db.begin().await.unwrap();
        config.lock_execution_policy(&txn, true).await.unwrap();
        crate::admission::reserve(&txn).await.unwrap();
        let turn = crate::admission::request(&txn, a, now + 5001, true, 8)
            .await
            .unwrap();
        assert!(turn.admitted && !turn.contested); // C expired
        txn.commit().await.unwrap();
    }

    #[tokio::test]
    async fn sqlite_admission_guards_reject_queue_corruption_and_replacement() {
        let db = database().await;
        let config = RelayConfig::default();
        config.verify_execution_admission(&db).await.unwrap();
        let owner = Uuid::new_v4().to_string();
        let other = Uuid::new_v4().to_string();
        let expiry = rustok_outbox_storage::database_now(&db)
            .await
            .unwrap()
            .timestamp_millis()
            + 4000;
        db.execute_unprepared(&format!(
            "INSERT INTO outbox_admission_waiters VALUES (1, '{owner}', {expiry})"
        ))
        .await
        .unwrap();
        for sql in [
            format!("INSERT INTO outbox_admission_waiters VALUES (3, '{other}', {expiry})"),
            format!(
                "INSERT INTO outbox_admission_waiters VALUES (2, '{other}', 9223372036854775807)"
            ),
            format!(
                "INSERT INTO outbox_admission_waiters VALUES (2, '00000000-0000-0000-0000-000000000000', {expiry})"
            ),
            format!("INSERT INTO outbox_admission_waiters VALUES (2.5, '{other}', {expiry})"),
            format!(
                "INSERT OR REPLACE INTO outbox_admission_waiters VALUES (1, '{other}', {expiry})"
            ),
            format!(
                "INSERT OR REPLACE INTO outbox_admission_waiters VALUES (2, '{owner}', {expiry})"
            ),
            format!(
                "INSERT OR REPLACE INTO outbox_admission_waiters (rowid,ticket,incarnation,expires_at_ms) SELECT rowid,2,'{other}',{expiry} FROM outbox_admission_waiters WHERE ticket=1"
            ),
            format!("UPDATE OR REPLACE outbox_admission_waiters SET incarnation = '{other}'"),
            "UPDATE outbox_admission_waiters SET ticket = 2".into(),
            "UPDATE outbox_admission_waiters SET rowid = rowid + 1".into(),
            "UPDATE outbox_admission_waiters SET expires_at_ms = expires_at_ms - 1".into(),
            "UPDATE outbox_admission_waiters SET expires_at_ms = 9223372036854775807".into(),
        ] {
            assert!(db.execute_unprepared(&sql).await.is_err(), "{sql}");
        }
        let row = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT ticket, incarnation, expires_at_ms FROM outbox_admission_waiters",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "ticket").unwrap(), 1);
        assert_eq!(row.try_get::<String>("", "incarnation").unwrap(), owner);
        assert_eq!(row.try_get::<i64>("", "expires_at_ms").unwrap(), expiry);
        db.execute_unprepared("DELETE FROM outbox_admission_waiters")
            .await
            .unwrap();
        // One statement inserts in ticket order; the 1025th row must abort
        // the entire statement, not leave a partially filled queue.
        let bulk = |n: u32| {
            format!(
                "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n < {n})
             INSERT INTO outbox_admission_waiters
             SELECT n, printf('00000000-0000-4000-8000-%012x', n),
               CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER) + 4000
             FROM seq ORDER BY n"
            )
        };
        assert!(db.execute_unprepared(&bulk(1025)).await.is_err());
        let count = || async {
            db.query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM outbox_admission_waiters",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "count")
            .unwrap()
        };
        assert_eq!(count().await, 0);
        db.execute_unprepared(&bulk(1024)).await.unwrap();
        assert_eq!(count().await, 1024);
    }

    #[tokio::test]
    async fn sqlite_claim_cursor_orders_parsed_instants_and_uuid_ties() {
        let db = database().await;
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let third = Uuid::from_u128(3);
        // The first two timestamps represent the same instant, but their
        // lexical order is reversed. The third is later despite sorting
        // before the first as text. Only claim selection is under test.
        for (id, created_at) in [
            (first, "2020-01-01T10:00:00+00:00"),
            (second, "2020-01-01T00:00:00-10:00"),
            (third, "2020-01-01T01:00:00-10:00"),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO sys_events (id, event_type, schema_version, payload, status, retry_count, created_at) VALUES (?, 'invalid.event', 1, '{}', 'pending', 0, ?)",
                [id.into(), created_at.to_owned().into()],
            ))
            .await
            .unwrap();
        }
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let initial = relay.claim_batch(2, horizon, None).await.unwrap();
        assert_eq!(
            initial.iter().map(|row| row.id).collect::<Vec<_>>(),
            vec![first, second]
        );
        let cursor = Some((initial[0].created_at, initial[0].id));
        for row in &initial {
            relay.release_unpublished_claim(row, None).await.unwrap();
        }
        // A released row on the cursor must not be revisited; the other
        // representation of the same instant must remain eligible.
        let next = relay.claim_batch(1, horizon, cursor).await.unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].id, second);
        let cursor = Some((next[0].created_at, next[0].id));
        relay
            .release_unpublished_claim(&next[0], None)
            .await
            .unwrap();
        let last = relay.claim_batch(1, horizon, cursor).await.unwrap();
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].id, third);
        let cursor = Some((last[0].created_at, last[0].id));
        relay
            .release_unpublished_claim(&last[0], None)
            .await
            .unwrap();
        assert!(
            relay
                .claim_batch(1, horizon, cursor)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn contested_claims_do_not_overtake_waiting_incarnations() {
        let db = database().await;
        db.execute_unprepared("UPDATE outbox_execution_policy SET max_in_flight = 2 WHERE id = 1")
            .await
            .unwrap();
        let config = RelayConfig::default();
        let a = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_config(config.clone());
        let b = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_config(config.clone());
        let c = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish)).with_config(config);
        let transport = crate::OutboxTransport::new(db.clone());
        for _ in 0..5 {
            transport
                .publish(EventEnvelope::new(
                    Uuid::new_v4(),
                    None,
                    rustok_events::DomainEvent::UserLoggedIn {
                        user_id: Uuid::new_v4(),
                    },
                ))
                .await
                .unwrap();
        }
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let held = a.claim_batch(2, horizon, None).await.unwrap();
        assert_eq!(held.len(), 2);
        assert!(b.claim_batch(2, horizon, None).await.unwrap().is_empty());
        assert!(c.claim_batch(2, horizon, None).await.unwrap().is_empty());
        for claim in &held {
            a.release_unpublished_claim(claim, None).await.unwrap();
        }
        assert!(a.claim_batch(2, horizon, None).await.unwrap().is_empty());
        assert!(c.claim_batch(2, horizon, None).await.unwrap().is_empty());
        let first = b.claim_batch(2, horizon, None).await.unwrap();
        assert_eq!(first.len(), 1);
        let second = c.claim_batch(2, horizon, None).await.unwrap();
        assert_eq!(second.len(), 1);
        assert_ne!(first[0].id, second[0].id);
        assert!(a.claim_batch(2, horizon, None).await.unwrap().is_empty());
    }

    #[test]
    fn admission_jitter_is_positive_bounded_and_preserves_poll_minimum() {
        for (minimum, span) in [(0, 8), (5, 8), (100, 10), (1000, 100), (60000, 100)] {
            let minimum = Duration::from_millis(minimum);
            assert_eq!(
                OutboxRelay::admission_delay(minimum, 0),
                minimum + Duration::from_millis(1)
            );
            assert_eq!(
                OutboxRelay::admission_delay(minimum, span - 1),
                minimum + Duration::from_millis(span as u64)
            );
            assert_eq!(
                OutboxRelay::admission_delay(minimum, span),
                minimum + Duration::from_millis(1)
            );
            let sampled = OutboxRelay::next_poll_delay(minimum);
            assert!(sampled > minimum && sampled <= minimum + Duration::from_millis(span as u64));
        }
        assert_eq!(
            OutboxRelay::admission_delay(Duration::MAX, 0),
            Duration::MAX
        );
    }

    #[tokio::test]
    async fn live_capacity_uses_fresh_clock_without_advancing_pass_eligibility() {
        let db = database().await;
        db.execute_unprepared("UPDATE outbox_execution_policy SET max_in_flight = 1 WHERE id = 1")
            .await
            .unwrap();
        let config = RelayConfig {
            claim_ttl: Duration::from_secs(2),
            publish_timeout: Duration::from_millis(200),
            ..Default::default()
        };
        let first = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_config(config.clone());
        let second =
            OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish)).with_config(config);
        first.config.verify_execution_admission(&db).await.unwrap();
        let transport = crate::OutboxTransport::new(db.clone());
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let reserved = envelope.id;
        transport.publish(envelope).await.unwrap();
        // Same instant, but a lexical timestamp twelve hours behind UTC.
        db.execute_raw(Statement::from_sql_and_values(DatabaseBackend::Sqlite,
            "UPDATE sys_events SET claimed_by = 'other-worker:live', claimed_at = strftime('%Y-%m-%dT%H:%M:%f', 'now', '-12 hours') || '-12:00' WHERE id = ?",
            [reserved.into()])).await.unwrap();
        let original = entity::Entity::find_by_id(reserved)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let available = envelope.id;
        transport.publish(envelope).await.unwrap();

        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        assert!(
            second
                .claim_batch(1, horizon, None)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            entity::Entity::find_by_id(reserved).one(&db).await.unwrap(),
            Some(original.clone())
        );
        tokio::time::sleep(Duration::from_millis(2100)).await;
        // The old reservation is expired now but was live at the pass horizon.
        let claimed = second.claim_batch(1, horizon, None).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, available);
        assert_eq!(
            entity::Entity::find_by_id(reserved).one(&db).await.unwrap(),
            Some(original)
        );
        let fresh = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        assert!(first.claim_batch(1, fresh, None).await.unwrap().is_empty());
        second
            .release_unpublished_claim(&claimed[0], None)
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        let cutoff = fresh - chrono::Duration::seconds(2);
        let expired = entity::Entity::find_by_id(reserved)
            .filter(OutboxRelay::claim_reclaimable_at(
                DatabaseBackend::Sqlite,
                cutoff,
            ))
            .one(&txn)
            .await
            .unwrap();
        assert!(expired.is_some());
        txn.commit().await.unwrap();
    }

    #[tokio::test]
    async fn execution_admission_does_not_update_an_already_bound_policy() {
        let db = database().await;
        let config = RelayConfig::default();
        config.verify_execution_admission(&db).await.unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER reject_synthetic_policy_update BEFORE UPDATE OF max_in_flight ON outbox_execution_policy
             BEGIN SELECT RAISE(ABORT, 'synthetic execution policy update'); END",
        ).await.unwrap();
        config.verify_execution_admission(&db).await.unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        relay.refresh_claim(&claimed).await.unwrap();
    }

    #[tokio::test]
    async fn claim_and_refresh_reject_cross_trigger_execution_policy_rewrites() {
        let db = database().await;
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
        relay.config.verify_execution_admission(&db).await.unwrap();
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let before = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();

        // Isolate independent transaction readback from SQL policy guards.
        db.execute_unprepared("DROP TRIGGER outbox_execution_policy_guard")
            .await
            .unwrap();
        let rewrite = "CREATE TRIGGER rewrite_policy_on_claim AFTER UPDATE OF claimed_by ON sys_events
             WHEN NEW.claimed_by IS NOT NULL AND NEW.claimed_by IS NOT OLD.claimed_by
             BEGIN UPDATE outbox_execution_policy SET max_in_flight = max_in_flight + 1 WHERE id = 1; END";
        db.execute_unprepared(rewrite).await.unwrap();
        let error = relay.claim_batch(1, horizon, None).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("execution policy changed during claim admission")
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(before)
        );
        db.execute_unprepared("DROP TRIGGER rewrite_policy_on_claim")
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        db.execute_unprepared(rewrite).await.unwrap();
        let error = relay.refresh_claim(&claimed).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("execution policy changed during claim admission")
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(claimed.clone())
        );
        let row = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT max_in_flight FROM outbox_execution_policy WHERE id = 1",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "max_in_flight").unwrap(), 8);
        db.execute_unprepared("DROP TRIGGER rewrite_policy_on_claim")
            .await
            .unwrap();
        relay.refresh_claim(&claimed).await.unwrap();
    }

    #[tokio::test]
    async fn rewritten_claim_and_refresh_roll_back_the_full_transition() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let before = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        // Fault injection isolates the runtime readback from the state guard.
        db.execute_unprepared(
            "DROP TRIGGER outbox_event_state_update_guard; DROP TRIGGER outbox_retry_deadline_guard",
        )
        .await
        .unwrap();
        let rewrite = "CREATE TRIGGER rewrite_claim AFTER UPDATE OF claimed_by ON sys_events
             WHEN NEW.claimed_by IS NOT NULL AND NEW.claimed_by IS NOT OLD.claimed_by
             BEGIN UPDATE sys_events SET retry_count = NEW.retry_count + 1 WHERE id = NEW.id; END";
        db.execute_unprepared(rewrite).await.unwrap();
        let error = relay.claim_batch(1, horizon, None).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("claim batch transition readback mismatch"),
            "{error}"
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(before)
        );
        db.execute_unprepared("DROP TRIGGER rewrite_claim")
            .await
            .unwrap();

        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let mut stale = claimed.clone();
        stale.retry_count += 1;
        assert!(relay.refresh_claim(&stale).await.is_err());
        db.execute_unprepared(rewrite).await.unwrap();
        let error = relay.refresh_claim(&claimed).await.unwrap_err();
        assert!(
            error.to_string().contains("transition readback mismatch"),
            "{error}"
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(claimed.clone())
        );
        db.execute_unprepared("DROP TRIGGER rewrite_claim")
            .await
            .unwrap();
        relay.refresh_claim(&claimed).await.unwrap();
    }

    #[tokio::test]
    async fn suppressed_claim_batch_rolls_back_other_claims() {
        let db = database().await;
        let mut ids = Vec::new();
        for _ in 0..2 {
            let envelope = EventEnvelope::new(
                Uuid::new_v4(),
                None,
                rustok_events::DomainEvent::UserLoggedIn {
                    user_id: Uuid::new_v4(),
                },
            );
            ids.push(envelope.id);
            crate::OutboxTransport::new(db.clone())
                .publish(envelope)
                .await
                .unwrap();
        }
        db.execute_unprepared(
            "CREATE TRIGGER suppress_claim BEFORE UPDATE OF claimed_by ON sys_events
             WHEN NEW.claimed_by IS NOT NULL AND OLD.id = (SELECT id FROM sys_events ORDER BY id LIMIT 1)
             BEGIN SELECT RAISE(IGNORE); END"
        ).await.unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
        assert!(relay.process_pending_once(None).await.is_err());
        for id in ids {
            let row = entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert!(row.claimed_by.is_none());
            assert_eq!(row.retry_count, 0);
        }
    }

    #[tokio::test]
    async fn rewritten_dispatch_outcomes_roll_back_event_and_attempt_together() {
        for trigger in [
            "CREATE TRIGGER rewrite_outcome AFTER UPDATE OF status ON sys_events WHEN NEW.status = 'dispatched' BEGIN UPDATE sys_events SET retry_count = NEW.retry_count + 1 WHERE id = NEW.id; END",
            "CREATE TRIGGER rewrite_outcome AFTER UPDATE OF state ON outbox_dispatch_attempts WHEN NEW.state = 'confirmed' BEGIN UPDATE outbox_dispatch_attempts SET state = 'uncertain' WHERE id = NEW.id; END",
        ] {
            let db = database().await;
            let envelope = EventEnvelope::new(
                Uuid::new_v4(),
                None,
                rustok_events::DomainEvent::UserLoggedIn {
                    user_id: Uuid::new_v4(),
                },
            );
            let id = envelope.id;
            crate::OutboxTransport::new(db.clone())
                .publish(envelope)
                .await
                .unwrap();
            let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
            let horizon = rustok_outbox_storage::observe_database_clock(&db)
                .await
                .unwrap();
            let claimed = relay
                .claim_batch(1, horizon, None)
                .await
                .unwrap()
                .pop()
                .unwrap();
            let renewed = relay.refresh_claim(&claimed).await.unwrap();
            let AttemptAdmission::Ready(attempt) =
                relay.begin_dispatch_attempt(&renewed).await.unwrap()
            else {
                panic!("intent");
            };
            let before = attempts::Entity::find_by_id(attempt)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            // Exercise relay readback independently of the database history guard.
            db.execute_unprepared("DROP TRIGGER outbox_attempt_update_guard")
                .await
                .unwrap();
            db.execute_unprepared(trigger).await.unwrap();
            assert!(relay.mark_dispatched(&renewed, attempt).await.is_err());
            assert_eq!(
                entity::Entity::find_by_id(id).one(&db).await.unwrap(),
                Some(renewed.clone())
            );
            assert_eq!(
                attempts::Entity::find_by_id(attempt)
                    .one(&db)
                    .await
                    .unwrap(),
                Some(before)
            );
            db.execute_unprepared("DROP TRIGGER rewrite_outcome")
                .await
                .unwrap();
            relay.mark_dispatched(&renewed, attempt).await.unwrap();
        }
    }

    #[tokio::test]
    async fn backoff_reaches_cap_without_overflow_or_fixed_exponent_ceiling() {
        let relay = OutboxRelay::new(database().await, Arc::new(RejectUnexpectedPublish))
            .with_config(RelayConfig {
                backoff_base: Duration::from_millis(1),
                backoff_max: Duration::from_secs(1000),
                ..RelayConfig::default()
            });
        assert_eq!(
            relay.backoff_duration(1).unwrap(),
            chrono::Duration::milliseconds(1)
        );
        assert_eq!(
            relay.backoff_duration(18).unwrap(),
            chrono::Duration::milliseconds(131_072)
        );
        assert_eq!(
            relay.jittered_backoff(18, 0).unwrap(),
            chrono::Duration::milliseconds(65_536)
        );
        assert_eq!(
            relay.jittered_backoff(18, 65_536).unwrap(),
            chrono::Duration::milliseconds(131_072)
        );
        assert_eq!(
            relay.jittered_backoff(1, u128::MAX).unwrap(),
            chrono::Duration::milliseconds(1)
        );
        assert_eq!(
            relay.backoff_duration(i32::MAX).unwrap(),
            chrono::Duration::seconds(1000)
        );
        let invalid = relay.with_config(RelayConfig {
            backoff_max: Duration::MAX,
            ..RelayConfig::default()
        });
        assert!(invalid.validate_config().is_err());
    }

    #[tokio::test]
    async fn invalid_payload_reaches_dlq_instead_of_remaining_claimed() {
        let db = database().await;
        let event_id = Uuid::new_v4();
        entity::Entity::insert(entity::ActiveModel {
            id: Set(event_id),
            tenant_id: Set(None),
            event_type: Set("invalid.event".to_string()),
            schema_version: Set(1),
            payload: Set(serde_json::json!({ "not": "an envelope" })),
            status: Set(SysEventStatus::Pending),
            retry_count: Set(0),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(Utc::now()),
            dispatched_at: Set(None),
        })
        .exec_without_returning(&db)
        .await
        .expect("insert poison event");

        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish)).with_config(
            RelayConfig {
                max_attempts: 1,
                worker_id: "poison-test".to_string(),
                ..RelayConfig::default()
            },
        );

        assert_eq!(relay.process_pending_once(Some(1)).await.expect("relay"), 1);

        let event = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .expect("query")
            .expect("event");
        assert_eq!(event.status, SysEventStatus::Failed);
        assert_eq!(event.retry_count, 1);
        assert!(event.claimed_by.is_none());
        assert!(event.claimed_at.is_none());
        assert!(
            event
                .last_error
                .as_deref()
                .is_some_and(|message| message.contains("Serialization error"))
        );
    }

    #[tokio::test]
    async fn sealed_contract_envelope_is_dispatched_without_root_deserialization() {
        let db = database().await;
        let envelope = ContractEventEnvelope::new(
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            MarketplaceListingEvent::MarketplaceListingPublished {
                listing_id: Uuid::new_v4(),
                seller_id: Uuid::new_v4(),
                master_product_id: Uuid::new_v4(),
                master_variant_id: Uuid::new_v4(),
                market_slug: "us-market".to_string(),
                channel_slug: "web-store".to_string(),
                terms_version: 2,
            },
        )
        .expect("valid contract envelope");
        let event_id = envelope.id();
        entity::Entity::insert(entity::ActiveModel {
            id: Set(event_id),
            tenant_id: Set(Some(envelope.tenant_id())),
            event_type: Set(envelope.event_type().to_string()),
            schema_version: Set(i16::try_from(envelope.schema_version()).unwrap()),
            payload: Set(serde_json::to_value(&envelope).unwrap()),
            status: Set(SysEventStatus::Pending),
            retry_count: Set(0),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(Utc::now()),
            dispatched_at: Set(None),
        })
        .exec_without_returning(&db)
        .await
        .expect("insert contract event");

        let stored = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .expect("query")
            .expect("event");
        assert!(OutboxRelay::decode_envelope(&stored).is_ok());
        let mut wrong_id = stored.clone();
        wrong_id.id = Uuid::new_v4();
        assert!(OutboxRelay::decode_envelope(&wrong_id).is_err());
        let mut wrong_tenant = stored.clone();
        wrong_tenant.tenant_id = Some(Uuid::new_v4());
        assert!(OutboxRelay::decode_envelope(&wrong_tenant).is_err());

        let target = Arc::new(CaptureContractPublish {
            event_types: Mutex::new(Vec::new()),
        });
        let relay = OutboxRelay::new(db.clone(), target.clone()).with_config(RelayConfig {
            worker_id: "contract-test".to_string(),
            ..RelayConfig::default()
        });
        assert_eq!(relay.process_pending_once(Some(1)).await.expect("relay"), 1);

        let event = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .expect("query")
            .expect("event");
        assert_eq!(event.status, SysEventStatus::Dispatched);
        let event_types = target.event_types.lock().expect("capture lock").clone();
        assert_eq!(
            event_types,
            vec!["marketplace.listing.published".to_string()]
        );
    }

    #[tokio::test]
    async fn queued_claim_is_refreshed_and_old_snapshot_is_fenced() {
        let db = database().await;
        RelayConfig::default()
            .verify_execution_admission(&db)
            .await
            .expect("bind execution policy");
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let event_id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .expect("persist event");
        let claim_at = rustok_outbox_storage::database_now(&db).await.unwrap();
        entity::Entity::update_many()
            .filter(entity::Column::Id.eq(event_id))
            .set(entity::ActiveModel {
                claimed_by: Set(Some("queued-worker".to_string())),
                claimed_at: Set(Some(claim_at)),
                ..Default::default()
            })
            .exec(&db)
            .await
            .expect("queue claim");
        let queued = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .expect("query")
            .expect("event");
        let relay = OutboxRelay::new(db, Arc::new(RejectUnexpectedPublish));
        assert!(OutboxRelay::decode_envelope(&queued).is_ok());
        let mut wrong_id = queued.clone();
        wrong_id.id = Uuid::new_v4();
        assert!(OutboxRelay::decode_envelope(&wrong_id).is_err());
        let mut wrong_tenant = queued.clone();
        wrong_tenant.tenant_id = Some(Uuid::new_v4());
        assert!(OutboxRelay::decode_envelope(&wrong_tenant).is_err());

        tokio::time::sleep(Duration::from_millis(2)).await;
        let renewed = relay.refresh_claim(&queued).await.expect("renew claim");
        assert_eq!(renewed.retry_count, 0);
        assert_ne!(renewed.claimed_by, queued.claimed_by);
        assert!(renewed.claimed_at > queued.claimed_at);
        let AttemptAdmission::Ready(attempt) = relay
            .begin_dispatch_attempt(&renewed)
            .await
            .expect("admission")
        else {
            panic!("intent");
        };
        assert!(relay.mark_dispatched(&queued, attempt).await.is_err());
        // A missing attempt must roll back the event ACK in the same transaction.
        assert!(
            relay
                .mark_dispatched(&renewed, Uuid::new_v4())
                .await
                .is_err()
        );
        let unchanged = entity::Entity::find_by_id(renewed.id)
            .one(&relay.db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(unchanged.status, SysEventStatus::Pending);
        assert_eq!(unchanged.claimed_by, renewed.claimed_by);
        relay
            .mark_dispatched(&renewed, attempt)
            .await
            .expect("current claim");
        assert_eq!(
            attempts::Entity::find_by_id(attempt)
                .one(&relay.db)
                .await
                .unwrap()
                .unwrap()
                .state,
            attempts::CONFIRMED
        );
    }

    #[tokio::test]
    async fn confirmed_primary_survives_retry_but_route_cannot_be_rebound() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let event_id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_delivery_route("external-fanout")
            .with_config(RelayConfig {
                backoff_base: Duration::from_millis(1),
                backoff_max: Duration::from_millis(1),
                ..RelayConfig::default()
            });
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt_id) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let scope = DeliveryScope {
            relay: relay.clone(),
            model: renewed.clone(),
            attempt_id,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        DELIVERY_SCOPE
            .scope(scope, async {
                publish_primary_with_checkpoint(event_id, true, true, async { Ok(()) })
                    .await
                    .unwrap();
            })
            .await;
        for sql in [
            "UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = NULL",
            "UPDATE outbox_delivery_checkpoints SET local_required = FALSE",
            "DELETE FROM outbox_delivery_checkpoints",
            "DELETE FROM outbox_dispatch_attempts",
            "DELETE FROM sys_events",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
        relay
            .mark_failed_attempt(
                &renewed,
                Error::External("local failure".into()),
                false,
                Some((attempt_id, OutboxRelay::claim_token(&renewed).unwrap())),
            )
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;

        // A freshly constructed relay reuses only the committed primary checkpoint.
        let restarted = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_delivery_route("external-fanout")
            .with_config(relay.config.clone());
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = restarted
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = restarted.refresh_claim(&claimed).await.unwrap();
        let changed = restarted.clone().with_delivery_route("local-only");
        assert!(matches!(
            changed.begin_dispatch_attempt(&renewed).await.unwrap(),
            AttemptAdmission::RouteConflict
        ));
        let AttemptAdmission::Ready(attempt_id) =
            restarted.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let scope = DeliveryScope {
            relay: restarted.clone(),
            model: renewed.clone(),
            attempt_id,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        DELIVERY_SCOPE
            .scope(scope, async {
                assert!(
                    publish_primary_with_checkpoint(event_id, false, true, async { Ok(()) })
                        .await
                        .is_err()
                );
                assert!(
                    publish_primary_with_checkpoint(event_id, true, false, async { Ok(()) })
                        .await
                        .is_err()
                );
                publish_primary_with_checkpoint(event_id, true, true, async {
                    Err(Error::External(
                        "confirmed primary must not be invoked again".into(),
                    ))
                })
                .await
                .unwrap();
            })
            .await;
        restarted
            .mark_dispatched(&renewed, attempt_id)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn broker_only_recovery_settles_without_spending_last_retry() {
        struct RecoveryTarget {
            checks: AtomicU64,
            sends: AtomicU64,
            reject_route: std::sync::atomic::AtomicBool,
        }
        #[async_trait::async_trait]
        impl EventTransport for RecoveryTarget {
            async fn publish(&self, _: EventEnvelope) -> Result<()> {
                self.sends.fetch_add(1, Ordering::Relaxed);
                Err(Error::External("recovery must not publish".into()))
            }
            fn reliability_level(&self) -> rustok_core::events::ReliabilityLevel {
                rustok_core::events::ReliabilityLevel::Streaming
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        #[async_trait::async_trait]
        impl BrokerOnlyRecoveryTransport for RecoveryTarget {
            async fn verify_recovery_route(&self, route: &str) -> Result<()> {
                self.checks.fetch_add(1, Ordering::Relaxed);
                if route != "broker-only-test" || self.reject_route.load(Ordering::Relaxed) {
                    return Err(Error::External("broker route rejected".into()));
                }
                Ok(())
            }
        }
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let config = RelayConfig {
            max_attempts: 1,
            claim_ttl: Duration::from_secs(2),
            publish_timeout: Duration::from_millis(200),
            ..Default::default()
        };
        let original = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_config(config.clone())
            .with_delivery_route("broker-only-test");
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = original
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = original.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt_id) =
            original.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let scope = DeliveryScope {
            relay: original.clone(),
            model: renewed,
            attempt_id,
            deadline: Instant::now() + Duration::from_millis(200),
        };
        DELIVERY_SCOPE
            .scope(scope, async {
                publish_primary_with_checkpoint(id, false, true, async { Ok(()) })
                    .await
                    .unwrap();
            })
            .await;
        let checkpoint = checkpoints::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        drop(original);
        tokio::time::sleep(Duration::from_millis(2100)).await;
        let target = Arc::new(RecoveryTarget {
            checks: AtomicU64::new(0),
            sends: AtomicU64::new(0),
            reject_route: std::sync::atomic::AtomicBool::new(true),
        });
        let restarted = OutboxRelay::new_broker_only(db.clone(), target.clone())
            .with_config(config)
            .with_delivery_route("broker-only-test");
        assert!(restarted.process_pending_once(None).await.is_err());
        let pending = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pending.retry_count, 0);
        assert_eq!(pending.status, SysEventStatus::Pending);
        assert_eq!(
            attempts::Entity::find_by_id(attempt_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .state,
            attempts::OPEN
        );
        target.reject_route.store(false, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_millis(2100)).await;
        let report = restarted.process_pending_once_report(None).await.unwrap();
        assert_eq!(report.success_total, 1);
        assert_eq!(report.failure_total, 0);
        assert_eq!(report.dlq_total, 0);
        assert_eq!(restarted.metrics().success_total, 1);
        assert_eq!(target.checks.load(Ordering::Relaxed), 2);
        assert_eq!(target.sends.load(Ordering::Relaxed), 0);
        let row = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.status, SysEventStatus::Dispatched);
        assert_eq!(row.retry_count, 0);
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint)
        );
        let history = attempts::Entity::find()
            .filter(attempts::Column::EventId.eq(id))
            .all(&db)
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, attempt_id);
        assert_eq!(history[0].state, attempts::CONFIRMED);
    }

    // Exercise the real relay error/timeout branch, not merely a manually
    // seeded checkpoint. The same target without the dedicated recovery
    // capability must remain conservative.
    #[tokio::test]
    async fn broker_only_current_failure_recovers_committed_acceptance_without_retry() {
        struct Target {
            sends: AtomicU64,
            checks: AtomicU64,
            timeout_after_confirmation: bool,
            reject_route: bool,
            confirm: bool,
        }

        #[async_trait::async_trait]
        impl EventTransport for Target {
            async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
                self.sends.fetch_add(1, Ordering::Relaxed);
                if self.confirm {
                    publish_primary_with_checkpoint(envelope.id, false, true, async { Ok(()) })
                        .await?;
                }
                if self.timeout_after_confirmation {
                    std::future::pending::<()>().await;
                }
                Err(Error::External(
                    "simulated failure after target entry".into(),
                ))
            }
            fn reliability_level(&self) -> rustok_core::events::ReliabilityLevel {
                rustok_core::events::ReliabilityLevel::Streaming
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }
        #[async_trait::async_trait]
        impl BrokerOnlyRecoveryTransport for Target {
            async fn verify_recovery_route(&self, route: &str) -> Result<()> {
                self.checks.fetch_add(1, Ordering::Relaxed);
                if self.reject_route || route != "current-broker-test" {
                    return Err(Error::External("recovery route rejected".into()));
                }
                Ok(())
            }
        }

        // (broker-only, confirm, timeout, reject route)
        for (broker_only, confirm, timeout, reject_route) in [
            (true, true, false, false),
            (true, true, true, false),
            (true, true, false, true),
            (true, false, false, false),
            (false, true, false, false),
        ] {
            let db = database().await;
            let envelope = EventEnvelope::new(
                Uuid::new_v4(),
                None,
                rustok_events::DomainEvent::UserLoggedIn {
                    user_id: Uuid::new_v4(),
                },
            );
            let id = envelope.id;
            crate::OutboxTransport::new(db.clone())
                .publish(envelope)
                .await
                .unwrap();
            let target = Arc::new(Target {
                sends: AtomicU64::new(0),
                checks: AtomicU64::new(0),
                timeout_after_confirmation: timeout,
                reject_route,
                confirm,
            });
            let relay = if broker_only {
                OutboxRelay::new_broker_only(db.clone(), target.clone())
            } else {
                OutboxRelay::new(db.clone(), target.clone())
            }
            .with_delivery_route("current-broker-test")
            .with_config(RelayConfig {
                max_attempts: 1,
                claim_ttl: Duration::from_secs(5),
                publish_timeout: Duration::from_millis(500),
                ..Default::default()
            });

            let report = relay.process_pending_once_report(None).await;
            let row = entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            let history = attempts::Entity::find()
                .filter(attempts::Column::EventId.eq(id))
                .all(&db)
                .await
                .unwrap();
            assert_eq!(history.len(), 1);
            assert_eq!(target.sends.load(Ordering::Relaxed), 1);
            assert_eq!(
                target.checks.load(Ordering::Relaxed),
                u64::from(broker_only && confirm)
            );
            if broker_only && confirm {
                assert_eq!(row.retry_count, 0);
                if reject_route {
                    assert!(report.is_err());
                    assert_eq!(row.status, SysEventStatus::Pending);
                    assert!(row.claimed_by.is_some());
                    assert_eq!(history[0].state, attempts::OPEN);
                } else {
                    let report = report.unwrap();
                    assert_eq!(report.success_total, 1);
                    assert_eq!(report.failure_total, 0);
                    assert_eq!(report.dlq_total, 0);
                    assert_eq!(relay.metrics().success_total, 1);
                    assert_eq!(row.status, SysEventStatus::Dispatched);
                    assert_eq!(history[0].state, attempts::CONFIRMED);
                }
            } else {
                let report = report.unwrap();
                assert_eq!(report.success_total, 0);
                assert_eq!(report.dlq_total, 1);
                assert_eq!(row.retry_count, 1);
                assert_eq!(row.status, SysEventStatus::Failed);
                assert_eq!(history[0].state, attempts::UNCERTAIN);
            }
            let read = db.begin().await.unwrap();
            assert_eq!(
                OutboxRelay::primary_attempt_identity(&read, id)
                    .await
                    .unwrap(),
                if confirm {
                    Some((history[0].id, false))
                } else {
                    None
                }
            );
            read.commit().await.unwrap();
        }
    }

    #[tokio::test]
    async fn broker_only_success_requires_durable_primary_acceptance() {
        struct Target {
            // None simulates a target that returns success without calling
            // the checkpoint wrapper. Some describes its chosen topology.
            topology: Option<(bool, bool)>,
            effects: AtomicU64,
        }

        #[async_trait::async_trait]
        impl EventTransport for Target {
            async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
                if let Some((local_required, checkpoint_enabled)) = self.topology {
                    // Simulate a misbehaving adapter which swallows a
                    // checkpoint error and nevertheless returns success.
                    drop(
                        publish_primary_with_checkpoint(
                            envelope.id,
                            local_required,
                            checkpoint_enabled,
                            async {
                                self.effects.fetch_add(1, Ordering::Relaxed);
                                Ok(())
                            },
                        )
                        .await,
                    );
                }
                Ok(())
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::Streaming
            }

            fn as_any(&self) -> &dyn Any {
                self
            }
        }

        #[async_trait::async_trait]
        impl BrokerOnlyRecoveryTransport for Target {
            async fn verify_recovery_route(&self, _: &str) -> Result<()> {
                Ok(())
            }
        }

        for (broker_only, topology, succeeds, effects) in [
            (true, None, false, 0),
            (true, Some((false, false)), false, 0),
            (true, Some((true, true)), false, 0),
            (true, Some((false, true)), true, 1),
            (false, None, true, 0),
            (false, Some((true, true)), true, 1),
        ] {
            let db = database().await;
            let envelope = EventEnvelope::new(
                Uuid::new_v4(),
                None,
                rustok_events::DomainEvent::UserLoggedIn {
                    user_id: Uuid::new_v4(),
                },
            );
            let id = envelope.id;
            crate::OutboxTransport::new(db.clone())
                .publish(envelope)
                .await
                .unwrap();
            let target = Arc::new(Target {
                topology,
                effects: AtomicU64::new(0),
            });
            let relay = if broker_only {
                OutboxRelay::new_broker_only(db.clone(), target.clone())
            } else {
                OutboxRelay::new(db.clone(), target.clone())
            }
            .with_delivery_route("broker-success-evidence");
            let report = relay.process_pending_once_report(None).await;
            let row = entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            let attempt = attempts::Entity::find()
                .filter(attempts::Column::EventId.eq(id))
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(target.effects.load(Ordering::Relaxed), effects);
            assert_eq!(row.retry_count, 0);
            if succeeds {
                assert_eq!(report.unwrap().success_total, 1);
                assert_eq!(row.status, SysEventStatus::Dispatched);
                assert_eq!(attempt.state, attempts::CONFIRMED);
            } else {
                assert!(matches!(
                    report,
                    Err(Error::External(message))
                        if message.contains("broker-only success lacks durable primary acceptance")
                ));
                assert_eq!(row.status, SysEventStatus::Pending);
                assert!(row.claimed_by.is_some());
                assert_eq!(attempt.state, attempts::OPEN);
                assert_eq!(relay.metrics().success_total, 0);
                let checkpoint = checkpoints::Entity::find_by_id(id)
                    .one(&db)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(checkpoint.local_required.is_none());
                assert!(checkpoint.primary_confirmed_at.is_none());
            }
        }
    }

    #[tokio::test]
    async fn broker_only_checkpoint_survives_failed_sql_ack_and_restart() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let config = RelayConfig {
            max_attempts: 3,
            backoff_base: Duration::from_millis(1),
            backoff_max: Duration::from_millis(1),
            claim_ttl: Duration::from_secs(2),
            publish_timeout: Duration::from_millis(500),
            ..Default::default()
        };
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_config(config.clone())
            .with_delivery_route("standalone-broker");
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt_id) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let calls = AtomicU64::new(0);
        let scope = DeliveryScope {
            relay: relay.clone(),
            model: renewed.clone(),
            attempt_id,
            deadline: Instant::now() + Duration::from_millis(500),
        };
        DELIVERY_SCOPE
            .scope(scope, async {
                publish_primary_with_checkpoint(id, false, true, async {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                })
                .await
                .unwrap();
            })
            .await;
        let checkpoint = checkpoints::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(checkpoint.local_required, Some(false));
        assert!(checkpoint.primary_confirmed_at.is_some());
        db.execute_unprepared(
            "CREATE TRIGGER reject_broker_ack BEFORE UPDATE OF status ON sys_events WHEN NEW.status = 'dispatched' BEGIN SELECT RAISE(ABORT, 'simulated settlement failure'); END",
        ).await.unwrap();
        assert!(relay.mark_dispatched(&renewed, attempt_id).await.is_err());
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint.clone())
        );
        assert_eq!(
            attempts::Entity::find_by_id(attempt_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .state,
            attempts::OPEN
        );
        db.execute_unprepared("DROP TRIGGER reject_broker_ack")
            .await
            .unwrap();
        drop(relay);
        tokio::time::sleep(Duration::from_millis(2100)).await;
        let restarted = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_config(config)
            .with_delivery_route("standalone-broker");
        // Recover the abandoned intent without any broker send.
        assert_eq!(restarted.process_pending_once(None).await.unwrap(), 1);
        tokio::time::sleep(Duration::from_millis(10)).await;
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = restarted
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = restarted.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt_id) =
            restarted.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let scope = DeliveryScope {
            relay: restarted.clone(),
            model: renewed.clone(),
            attempt_id,
            deadline: Instant::now() + Duration::from_millis(500),
        };
        DELIVERY_SCOPE
            .scope(scope, async {
                publish_primary_with_checkpoint(id, false, true, async {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Err(Error::External(
                        "must not send an accepted primary again".into(),
                    ))
                })
                .await
                .unwrap();
            })
            .await;
        // Independently verify that final SQL settlement cannot rewrite the
        // already committed primary checkpoint.
        db.execute_unprepared("DROP TRIGGER outbox_checkpoint_update_guard")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_success_checkpoint AFTER UPDATE OF state ON outbox_dispatch_attempts
             WHEN NEW.state = 'confirmed'
             BEGIN UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = NULL WHERE event_id = NEW.event_id; END",
        ).await.unwrap();
        assert!(
            restarted
                .mark_dispatched(&renewed, attempt_id)
                .await
                .is_err()
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(renewed.clone())
        );
        assert_eq!(
            attempts::Entity::find_by_id(attempt_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .state,
            attempts::OPEN
        );
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint.clone())
        );
        db.execute_unprepared("DROP TRIGGER rewrite_success_checkpoint")
            .await
            .unwrap();
        restarted
            .mark_dispatched(&renewed, attempt_id)
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint)
        );
        let row = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.status, SysEventStatus::Dispatched);
        assert_eq!(row.retry_count, 1);
    }

    #[tokio::test]
    async fn startup_route_admits_new_relay_after_original_route_drains() {
        use rustok_core::events::MemoryTransport;

        // An explicit test URL must point to a dedicated empty database.
        let db = match std::env::var("RUSTOK_OUTBOX_ROUTE_TEST_DATABASE_URL") {
            Ok(url) => {
                let db = Database::connect(url).await.unwrap();
                SysEventsMigration
                    .up(&SchemaManager::new(&db))
                    .await
                    .unwrap();
                db
            }
            Err(std::env::VarError::NotPresent) => database().await,
            Err(error) => panic!("invalid test database URL: {error}"),
        };
        let event = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let memory = Arc::new(MemoryTransport::default());
        let mut received = memory.event_bus().subscribe();
        let original =
            OutboxRelay::new(db.clone(), memory).with_delivery_route("server-iggy-fanout:previous");
        let changed = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_delivery_route("server-iggy-broker:replacement");
        crate::OutboxTransport::new(db.clone())
            .publish(event.clone())
            .await
            .unwrap();
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = original
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let claimed = original.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt) =
            original.begin_dispatch_attempt(&claimed).await.unwrap()
        else {
            panic!("expected the prior relay's dispatch attempt");
        };
        original
            .release_unpublished_claim(&claimed, Some(attempt))
            .await
            .unwrap();
        assert!(changed.verify_startup_route().await.is_err());
        assert_eq!(original.process_pending_once(None).await.unwrap(), 1);
        assert_eq!(received.try_recv().unwrap().id, event.id);
        changed.verify_startup_route().await.unwrap();
        assert_eq!(
            checkpoints::Entity::find_by_id(event.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .route_key,
            "server-iggy-fanout:previous"
        );
    }

    #[tokio::test]
    async fn route_conflict_quarantines_without_opening_another_dispatch_intent() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let event_id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let original = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_delivery_route("original");
        let target = Arc::new(CountUnexpectedPublish::default());
        let changed =
            OutboxRelay::new(db.clone(), target.clone()).with_delivery_route("incompatible");
        changed.verify_startup_route().await.unwrap();
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = original
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = original.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt_id) =
            original.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("expected dispatch intent");
        };
        assert!(changed.verify_startup_route().await.is_err());
        original
            .release_unpublished_claim(&renewed, Some(attempt_id))
            .await
            .unwrap();
        let checkpoint = checkpoints::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();

        original.verify_startup_route().await.unwrap();
        let before = entity::Entity::find_by_id(event_id).one(&db).await.unwrap();
        let error = changed
            .verify_startup_route()
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("original")
                && error.contains("incompatible")
                && error.contains(&event_id.to_string())
        );
        assert_eq!(
            entity::Entity::find_by_id(event_id).one(&db).await.unwrap(),
            before
        );
        assert_eq!(target.0.load(Ordering::Relaxed), 0);
        // Default budget is five: this must not attempt an illegal pending
        // retry, wait for lease expiry, or consume the whole retry budget.
        let report = changed.process_pending_once_report(None).await.unwrap();
        assert_eq!(report.claimed_count, 1);
        assert_eq!(report.processed_total, 1);
        assert_eq!(report.failure_total, 1);
        assert_eq!(report.dlq_total, 1);
        assert_eq!(report.retry_total, 0);
        assert_eq!(target.0.load(Ordering::Relaxed), 0);

        let failed = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(failed.status, SysEventStatus::Failed);
        assert_eq!(failed.retry_count, 1);
        assert!(failed.claimed_by.is_none() && failed.claimed_at.is_none());
        assert!(failed.next_attempt_at.is_none());
        assert!(
            failed
                .last_error
                .as_deref()
                .is_some_and(|error| error.contains("delivery route changed"))
        );
        assert_eq!(
            checkpoints::Entity::find_by_id(event_id)
                .one(&db)
                .await
                .unwrap()
                .as_ref(),
            Some(&checkpoint),
        );
        let history = attempts::Entity::find()
            .filter(attempts::Column::EventId.eq(event_id))
            .all(&db)
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, attempt_id);
        assert_eq!(history[0].state, attempts::NOT_STARTED);
        changed.verify_startup_route().await.unwrap();
        assert_eq!(changed.process_pending_once(None).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn abandoned_intent_consumes_retry_budget_without_republishing() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_delivery_route("test-primary-checkpoint")
            .with_config(RelayConfig {
                max_attempts: 1,
                claim_ttl: Duration::from_secs(1),
                publish_timeout: Duration::from_millis(100),
                ..Default::default()
            });
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        // Simulate a crash after committed primary acceptance, before the
        // full fanout outcome. Do not forge or backdate a claim timestamp.
        let scope = DeliveryScope {
            relay: relay.clone(),
            model: renewed.clone(),
            attempt_id: attempt,
            deadline: Instant::now() + Duration::from_millis(100),
        };
        DELIVERY_SCOPE
            .scope(scope, async {
                publish_primary_with_checkpoint(id, true, true, async { Ok(()) })
                    .await
                    .unwrap();
            })
            .await;
        let checkpoint = checkpoints::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(checkpoint.primary_confirmed_at.is_some());
        assert_eq!(checkpoint.local_required, Some(true));
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(relay.process_pending_once(None).await.unwrap(), 1);
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint)
        );
        let row = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.retry_count, 1);
        assert_eq!(row.status, SysEventStatus::Failed);
        let history = attempts::Entity::find()
            .filter(attempts::Column::EventId.eq(id))
            .all(&db)
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, attempt);
        assert_eq!(history[0].state, attempts::UNCERTAIN);
        assert!(history[0].finished_at.is_some());
        assert!(relay.mark_dispatched(&renewed, attempt).await.is_err());
        assert!(relay.recover_interrupted_attempt(&renewed).await.is_err());
        assert_eq!(relay.process_pending_once(None).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn checkpoint_and_settlement_reject_cross_trigger_attempt_rewrites() {
        for phase in ["prepare", "confirm", "success", "failure", "release"] {
            let db = database().await;
            let envelope = EventEnvelope::new(
                Uuid::new_v4(),
                None,
                rustok_events::DomainEvent::UserLoggedIn {
                    user_id: Uuid::new_v4(),
                },
            );
            let id = envelope.id;
            crate::OutboxTransport::new(db.clone())
                .publish(envelope)
                .await
                .unwrap();
            let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
                .with_delivery_route("test-primary-checkpoint");
            let horizon = rustok_outbox_storage::observe_database_clock(&db)
                .await
                .unwrap();
            let claimed = relay
                .claim_batch(1, horizon, None)
                .await
                .unwrap()
                .pop()
                .unwrap();
            let renewed = relay.refresh_claim(&claimed).await.unwrap();
            let AttemptAdmission::Ready(attempt_id) =
                relay.begin_dispatch_attempt(&renewed).await.unwrap()
            else {
                panic!("intent");
            };
            let scope = DeliveryScope {
                relay: relay.clone(),
                model: renewed.clone(),
                attempt_id,
                deadline: Instant::now() + Duration::from_secs(30),
            };
            if phase == "confirm" {
                assert!(!relay.prepare_primary(&scope, false, true).await.unwrap());
            }
            let before = attempts::Entity::find_by_id(attempt_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            let checkpoint = checkpoints::Entity::find_by_id(id).one(&db).await.unwrap();
            // Isolate independent runtime readback from SQL immutability and
            // time guards. The injected change leaves the intent open.
            db.execute_unprepared("DROP TRIGGER outbox_attempt_update_guard")
                .await
                .unwrap();
            db.execute_unprepared("DROP TRIGGER outbox_attempt_time_update_guard")
                .await
                .unwrap();
            let source = match phase {
                "prepare" => "AFTER UPDATE OF local_required ON outbox_delivery_checkpoints",
                "confirm" => "AFTER INSERT ON outbox_primary_attempts",
                _ => "AFTER INSERT ON outbox_attempt_settlements",
            };
            db.execute_unprepared(&format!(
                "CREATE TRIGGER rewrite_intent {source} BEGIN
                 UPDATE outbox_dispatch_attempts SET started_at = '2000-01-01T00:00:00+00:00'
                 WHERE event_id = NEW.event_id AND state = 'open'; END"
            ))
            .await
            .unwrap();
            let rejected = match phase {
                "prepare" => relay.prepare_primary(&scope, false, true).await.is_err(),
                "confirm" => relay.confirm_primary(&scope).await.is_err(),
                "success" => relay.mark_dispatched(&renewed, attempt_id).await.is_err(),
                "failure" => relay
                    .mark_failed_attempt(
                        &renewed,
                        Error::External("target failed".into()),
                        true,
                        Some((attempt_id, OutboxRelay::claim_token(&renewed).unwrap())),
                    )
                    .await
                    .is_err(),
                _ => relay
                    .release_unpublished_claim(&renewed, Some(attempt_id))
                    .await
                    .is_err(),
            };
            assert!(rejected, "{phase}");
            assert_eq!(
                entity::Entity::find_by_id(id).one(&db).await.unwrap(),
                Some(renewed),
                "{phase}"
            );
            assert_eq!(
                attempts::Entity::find_by_id(attempt_id)
                    .one(&db)
                    .await
                    .unwrap(),
                Some(before),
                "{phase}"
            );
            assert_eq!(
                checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
                checkpoint,
                "{phase}"
            );
            let txn = db.begin().await.unwrap();
            assert!(
                OutboxRelay::primary_attempt_identity(&txn, id)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(
                txn.query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    "SELECT expected_state FROM outbox_attempt_settlements WHERE attempt_id = ?",
                    [attempt_id.into()]
                ))
                .await
                .unwrap()
                .is_none()
            );
            txn.commit().await.unwrap();
        }
    }

    #[tokio::test]
    async fn failure_settlement_rolls_back_checkpoint_rewrite() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_delivery_route("test-primary-checkpoint");
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let scope = DeliveryScope {
            relay: relay.clone(),
            model: renewed.clone(),
            attempt_id: attempt,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        DELIVERY_SCOPE
            .scope(scope, async {
                publish_primary_with_checkpoint(id, true, true, async { Ok(()) })
                    .await
                    .unwrap();
            })
            .await;
        let checkpoint = checkpoints::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let before = attempts::Entity::find_by_id(attempt)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        // Disable only the checkpoint update guard to isolate the relay's
        // independent complete-write-set check from schema enforcement.
        db.execute_unprepared("DROP TRIGGER outbox_checkpoint_update_guard")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_failure_checkpoint AFTER UPDATE OF state ON outbox_dispatch_attempts
             WHEN NEW.state = 'uncertain'
             BEGIN UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = NULL WHERE event_id = NEW.event_id; END",
        ).await.unwrap();
        let token = OutboxRelay::claim_token(&renewed).unwrap();
        assert!(
            relay
                .mark_failed_attempt(
                    &renewed,
                    Error::External("local failure".into()),
                    false,
                    Some((attempt, token))
                )
                .await
                .is_err()
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(renewed.clone())
        );
        assert_eq!(
            attempts::Entity::find_by_id(attempt)
                .one(&db)
                .await
                .unwrap(),
            Some(before)
        );
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint.clone())
        );
        assert_eq!(relay.metrics().retry_total, 0);
        db.execute_unprepared("DROP TRIGGER rewrite_failure_checkpoint")
            .await
            .unwrap();
        relay
            .mark_failed_attempt(
                &renewed,
                Error::External("local failure".into()),
                false,
                Some((attempt, token)),
            )
            .await
            .unwrap();
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint)
        );
        assert_eq!(relay.metrics().retry_total, 1);
    }

    #[tokio::test]
    async fn proven_pre_call_cancellation_closes_intent_without_retry_charge() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        // Passing no attempt must not silently release a journalled claim.
        let open = attempts::Entity::find_by_id(attempt)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(
            relay
                .release_unpublished_claim(&renewed, None)
                .await
                .is_err()
        );
        assert!(
            relay
                .mark_failed_attempt(&renewed, Error::Validation("invalid".into()), true, None)
                .await
                .is_err()
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(renewed.clone())
        );
        assert_eq!(
            attempts::Entity::find_by_id(attempt)
                .one(&db)
                .await
                .unwrap(),
            Some(open)
        );
        relay
            .release_unpublished_claim(&renewed, Some(attempt))
            .await
            .unwrap();
        let row = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.retry_count, 0);
        assert_eq!(row.status, SysEventStatus::Pending);
        assert!(row.claimed_by.is_none());
        assert_eq!(
            attempts::Entity::find_by_id(attempt)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .state,
            attempts::NOT_STARTED
        );
    }

    #[tokio::test]
    async fn unpublished_claim_release_rolls_back_checkpoint_rewrites() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish))
            .with_delivery_route("test-primary-checkpoint")
            .with_config(RelayConfig {
                backoff_base: Duration::from_millis(1),
                backoff_max: Duration::from_millis(1),
                ..RelayConfig::default()
            });
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt_id) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let scope = DeliveryScope {
            relay: relay.clone(),
            model: renewed.clone(),
            attempt_id,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        DELIVERY_SCOPE
            .scope(scope, async {
                publish_primary_with_checkpoint(id, true, true, async { Ok(()) })
                    .await
                    .unwrap();
            })
            .await;
        relay
            .mark_failed_attempt(
                &renewed,
                Error::External("local failure".into()),
                false,
                Some((attempt_id, OutboxRelay::claim_token(&renewed).unwrap())),
            )
            .await
            .unwrap();
        let checkpoint = checkpoints::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(checkpoint.primary_confirmed_at.is_some());
        tokio::time::sleep(Duration::from_millis(5)).await;

        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        // Isolate independent write-set verification from the schema guard.
        db.execute_unprepared("DROP TRIGGER outbox_checkpoint_update_guard")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_release_checkpoint AFTER UPDATE OF claimed_by ON sys_events
             WHEN OLD.claimed_by IS NOT NULL AND NEW.claimed_by IS NULL
             BEGIN UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = NULL WHERE event_id = NEW.id; END",
        ).await.unwrap();
        assert!(
            relay
                .release_unpublished_claim(&renewed, None)
                .await
                .is_err()
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(renewed.clone())
        );
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint.clone())
        );
        db.execute_unprepared("DROP TRIGGER rewrite_release_checkpoint")
            .await
            .unwrap();

        let AttemptAdmission::Ready(attempt) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let before = attempts::Entity::find_by_id(attempt)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_cancel_checkpoint AFTER UPDATE OF state ON outbox_dispatch_attempts
             WHEN NEW.state = 'not_started'
             BEGIN UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = NULL WHERE event_id = NEW.event_id; END",
        ).await.unwrap();
        assert!(
            relay
                .release_unpublished_claim(&renewed, Some(attempt))
                .await
                .is_err()
        );
        assert_eq!(
            entity::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(renewed.clone())
        );
        assert_eq!(
            attempts::Entity::find_by_id(attempt)
                .one(&db)
                .await
                .unwrap(),
            Some(before)
        );
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint.clone())
        );

        db.execute_unprepared("DROP TRIGGER rewrite_cancel_checkpoint")
            .await
            .unwrap();
        relay
            .release_unpublished_claim(&renewed, Some(attempt))
            .await
            .unwrap();
        let row = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.retry_count, renewed.retry_count);
        assert_eq!(row.next_attempt_at, renewed.next_attempt_at);
        assert!(row.claimed_by.is_none());
        assert!(row.claimed_at.is_none());
        assert_eq!(
            attempts::Entity::find_by_id(attempt)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .state,
            attempts::NOT_STARTED
        );
        assert_eq!(
            checkpoints::Entity::find_by_id(id).one(&db).await.unwrap(),
            Some(checkpoint)
        );
    }

    #[tokio::test]
    async fn last_effect_admission_rejects_expired_budget_and_lost_claim() {
        let db = database().await;
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        let AttemptAdmission::Ready(attempt_id) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        let live = DeliveryScope {
            relay: relay.clone(),
            model: renewed.clone(),
            attempt_id,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        let expired = DeliveryScope {
            deadline: Instant::now(),
            ..live.clone()
        };
        let calls = std::sync::atomic::AtomicUsize::new(0);
        DELIVERY_SCOPE
            .scope(expired.clone(), async {
                assert!(
                    publish_primary_with_checkpoint(id, true, true, async {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(())
                    })
                    .await
                    .is_err()
                );
            })
            .await;
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        with_event_dispatch_fence(Arc::new(expired), async {
            assert!(
                rustok_core::events::check_event_dispatch(&id.to_string())
                    .await
                    .is_err()
            );
        })
        .await;
        with_event_dispatch_fence(Arc::new(live.clone()), async {
            assert!(
                rustok_core::events::check_event_dispatch(&Uuid::new_v4().to_string())
                    .await
                    .is_err()
            );
            rustok_core::events::check_event_dispatch(&id.to_string())
                .await
                .unwrap();
            relay
                .release_unpublished_claim(&renewed, Some(attempt_id))
                .await
                .unwrap();
            assert!(
                rustok_core::events::check_event_dispatch(&id.to_string())
                    .await
                    .is_err()
            );
        })
        .await;
        // No scope outside relay; direct transport compatibility is preserved.
        rustok_core::events::check_event_dispatch(&id.to_string())
            .await
            .unwrap();
        assert_eq!(
            attempts::Entity::find_by_id(attempt_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .state,
            attempts::NOT_STARTED
        );
    }

    #[tokio::test]
    async fn expired_claim_cannot_be_refreshed_without_reclaim() {
        let db = database().await;
        let config = RelayConfig {
            claim_ttl: Duration::from_millis(5),
            publish_timeout: Duration::from_millis(1),
            ..Default::default()
        };
        config
            .verify_execution_admission(&db)
            .await
            .expect("bind execution policy");
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let claim_at = rustok_outbox_storage::database_now(&db).await.unwrap();
        entity::Entity::update_many()
            .filter(entity::Column::Id.eq(id))
            .set(entity::ActiveModel {
                claimed_by: Set(Some("expired-worker".into())),
                claimed_at: Set(Some(claim_at)),
                ..Default::default()
            })
            .exec(&db)
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        let row = entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let relay = OutboxRelay::new(db, Arc::new(RejectUnexpectedPublish)).with_config(config);
        assert!(relay.refresh_claim(&row).await.is_err());
    }

    #[tokio::test]
    async fn unresolved_attempt_blocks_forged_dispatch_ack_and_retention() {
        let db = database().await;
        let transport = crate::OutboxTransport::new(db.clone());
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let id = envelope.id;
        transport.publish(envelope).await.unwrap();
        let relay = OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish));
        let horizon = rustok_outbox_storage::observe_database_clock(&db)
            .await
            .unwrap();
        let claimed = relay
            .claim_batch(1, horizon, None)
            .await
            .unwrap()
            .pop()
            .unwrap();
        let renewed = relay.refresh_claim(&claimed).await.unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
        let AttemptAdmission::Ready(attempt) =
            relay.begin_dispatch_attempt(&renewed).await.unwrap()
        else {
            panic!("intent");
        };
        // A forged completion timestamp predating the open intent is rejected.
        assert!(
            entity::Entity::update_many()
                .filter(entity::Column::Id.eq(id))
                .set(entity::ActiveModel {
                    status: Set(SysEventStatus::Dispatched),
                    dispatched_at: Set(Some(renewed.claimed_at.expect("claim timestamp"))),
                    claimed_by: Set(None),
                    claimed_at: Set(None),
                    ..Default::default()
                })
                .exec(&db)
                .await
                .is_err()
        );
        assert!(transport.acknowledge(id).await.is_err());
        let retention =
            crate::OutboxRetention::new(db.clone()).with_config(crate::OutboxRetentionConfig {
                retention: chrono::Duration::milliseconds(1),
                ..Default::default()
            });
        assert_eq!(retention.prune_once().await.unwrap().pruned, 0);
        assert!(
            db.execute_unprepared("DELETE FROM sys_events")
                .await
                .is_err()
        );
        relay
            .release_unpublished_claim(&renewed, Some(attempt))
            .await
            .unwrap();
        transport.acknowledge(id).await.unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        assert_eq!(retention.prune_once().await.unwrap().pruned, 1);
    }

    #[tokio::test]
    async fn stale_worker_cannot_complete_a_reclaimed_event() {
        let db = database().await;
        let config = RelayConfig {
            claim_ttl: Duration::from_millis(5),
            publish_timeout: Duration::from_millis(1),
            worker_id: "old-worker".to_string(),
            ..Default::default()
        };
        config
            .verify_execution_admission(&db)
            .await
            .expect("bind execution policy");
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            rustok_events::DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        let event_id = envelope.id;
        crate::OutboxTransport::new(db.clone())
            .publish(envelope)
            .await
            .unwrap();
        let first_claim_at = rustok_outbox_storage::database_now(&db).await.unwrap();
        let mut first_claim: entity::ActiveModel = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .into();
        first_claim.claimed_by = Set(Some("old-worker".to_string()));
        first_claim.claimed_at = Set(Some(first_claim_at));
        first_claim.update(&db).await.expect("first claim");
        let old_model = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();

        tokio::time::sleep(Duration::from_millis(10)).await;
        let second_claim_at = rustok_outbox_storage::database_now(&db).await.unwrap();
        let mut reclaimed: entity::ActiveModel = old_model.clone().into();
        reclaimed.claimed_by = Set(Some("new-worker".to_string()));
        reclaimed.claimed_at = Set(Some(second_claim_at));
        reclaimed.update(&db).await.expect("reclaim event");

        let relay =
            OutboxRelay::new(db.clone(), Arc::new(RejectUnexpectedPublish)).with_config(config);
        assert!(relay.refresh_claim(&old_model).await.is_err());
        assert!(relay.process_claimed_event(&old_model).await.is_err());
        assert!(
            relay
                .mark_dispatched(&old_model, Uuid::new_v4())
                .await
                .is_err()
        );

        let event = entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .expect("query")
            .expect("event");
        assert_eq!(event.status, SysEventStatus::Pending);
        assert_eq!(event.claimed_by.as_deref(), Some("new-worker"));
    }

    #[test]
    fn checkpointed_delivery_requires_explicit_stable_route_identity() {
        assert!(validate_checkpoint_delivery_route("unclassified").is_err());
        assert!(validate_checkpoint_delivery_route(" ").is_err());
        assert!(validate_checkpoint_delivery_route(" external-fanout ").is_err());
        assert!(validate_checkpoint_delivery_route("external-fanout").is_ok());
    }
}
