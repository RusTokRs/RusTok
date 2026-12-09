use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Statement,
    TransactionTrait,
    sea_query::{Expr, LockBehavior, LockType},
};

use rustok_core::{Error, Result};

use crate::entity;
use crate::entity::SysEventStatus;

/// Upper bound on the rows one prune run deletes.
///
/// Retention deletes delivered rows in bounded batches so a large backlog is
/// trimmed over several runs instead of holding one long write transaction.
pub use rustok_outbox_storage::DEFAULT_RETENTION_BATCH_SIZE as DEFAULT_OUTBOX_RETENTION_BATCH_SIZE;

/// Retention window and batch size of the delivered-event pruner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutboxRetentionConfig {
    /// How long a delivered event is kept before it may be pruned.
    pub retention: chrono::Duration,
    pub batch_size: u64,
    /// How long a dead-lettered (`failed`) event is kept before it may be
    /// pruned, measured from `created_at`. `None` (the default) keeps the
    /// DLQ forever: pruning it is an explicit operator decision, because a
    /// failed row is the only record that the event never landed. Required
    /// consumer acknowledgements remain mandatory even with this window.
    pub failed_retention: Option<chrono::Duration>,
    /// How long a terminal (`completed`/`failed`) owner-operation receipt
    /// is kept before it may be pruned, measured from `completed_at`.
    /// `None` (the default) keeps receipts forever; once a receipt is
    /// pruned, a late retry with the same idempotency key runs again.
    pub receipt_retention: Option<chrono::Duration>,
}

impl Default for OutboxRetentionConfig {
    fn default() -> Self {
        Self {
            retention: chrono::Duration::days(30),
            batch_size: DEFAULT_OUTBOX_RETENTION_BATCH_SIZE,
            failed_retention: None,
            receipt_retention: None,
        }
    }
}

impl OutboxRetentionConfig {
    /// Rejects a configuration that would either delete too eagerly or never
    /// finish trimming the table.
    pub fn validate(&self) -> Result<()> {
        if self.retention <= chrono::Duration::zero() {
            return Err(Error::Validation(
                "outbox retention window must be positive".to_string(),
            ));
        }
        if let Some(failed_retention) = self.failed_retention
            && failed_retention <= chrono::Duration::zero()
        {
            return Err(Error::Validation(
                "outbox failed-event retention window must be positive".to_string(),
            ));
        }
        if let Some(receipt_retention) = self.receipt_retention
            && receipt_retention <= chrono::Duration::zero()
        {
            return Err(Error::Validation(
                "outbox operation-receipt retention window must be positive".to_string(),
            ));
        }
        for window in [
            Some(self.retention),
            self.failed_retention,
            self.receipt_retention,
        ]
        .into_iter()
        .flatten()
        {
            if window != chrono::Duration::milliseconds(window.num_milliseconds()) {
                return Err(Error::Validation(
                    "outbox event retention windows must use whole milliseconds".into(),
                ));
            }
        }
        let maximum = chrono::Duration::days(3650);
        if self.retention > maximum
            || self.failed_retention.is_some_and(|window| window > maximum)
            || self
                .receipt_retention
                .is_some_and(|window| window > maximum)
        {
            return Err(Error::Validation(
                "outbox retention windows must not exceed 3650 days".to_string(),
            ));
        }
        if !(1..=rustok_outbox_storage::MAX_RETENTION_BATCH_SIZE).contains(&self.batch_size) {
            return Err(Error::Validation(format!(
                "outbox retention batch size must be between 1 and {}",
                rustok_outbox_storage::MAX_RETENTION_BATCH_SIZE
            )));
        }
        Ok(())
    }
}

/// Result of one bounded prune run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutboxPruneReport {
    /// Delivered rows deleted by this run.
    pub pruned: u64,
    /// Dead-lettered rows deleted by this run (only when a failed-event
    /// retention window is configured).
    pub pruned_failed: u64,
    /// Terminal owner-operation receipts deleted by this run (only when a
    /// receipt retention window is configured).
    pub pruned_receipts: u64,
    /// Whether a candidate batch filled its limit. Busy skipped rows may
    /// still remain even when this is false.
    pub batch_exhausted: bool,
}

/// Bounded retention for `sys_events`.
///
/// The outbox is both the delivery queue and the durable record of what was
/// delivered. By default only aged dispatched rows are eligible; an explicit
/// failed-event window also permits aged DLQ rows. Every event deletion
/// requires all registered durable consumers to have acknowledged it.
/// Pending rows are never pruned. A dispatched row without `dispatched_at` is left alone,
/// so the pruner can never delete a row whose delivery age is unknown.
#[derive(Clone)]
pub struct OutboxRetention {
    db: DatabaseConnection,
    config: OutboxRetentionConfig,
}

impl OutboxRetention {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            config: OutboxRetentionConfig::default(),
        }
    }

    pub fn with_config(mut self, config: OutboxRetentionConfig) -> Self {
        self.config = config;
        self
    }

    pub fn config(&self) -> OutboxRetentionConfig {
        self.config
    }

    /// Deletes up to `batch_size` delivered rows older than the retention
    /// window and reports how much was pruned.
    ///
    /// Select and lock eligible rows under the policy and consumer registry
    /// fences, skipping busy PostgreSQL rows. Recheck the same predicates
    /// before deletion; a contended row is left for a later sweep.
    pub async fn prune_once(&self) -> Result<OutboxPruneReport> {
        self.config.validate()?;
        rustok_outbox_storage::idempotency::verify_receipt_retention_policy(
            &self.db,
            self.config.receipt_retention,
        )
        .await
        .map_err(|error| Error::External(error.to_string()))?;
        self.verify_event_retention_policy().await?;
        let horizon = rustok_outbox_storage::observe_database_clock(&self.db).await?;
        let (deleted, batch_exhausted) = self
            .prune_events(
                SysEventStatus::Dispatched,
                entity::Column::DispatchedAt,
                self.config.retention,
                horizon,
            )
            .await?;

        if deleted > 0 {
            rustok_telemetry::metrics::record_outbox_pruned(deleted);
            tracing::info!(
                pruned_events = deleted,
                batch_exhausted,
                retention_seconds = self.config.retention.num_seconds(),
                "Pruned delivered outbox events"
            );
        }
        let (pruned_failed, pruned_receipts, secondary_exhausted) =
            self.prune_secondary(horizon).await?;
        rustok_telemetry::metrics::record_outbox_retention_run();

        Ok(OutboxPruneReport {
            pruned: deleted,
            pruned_failed,
            pruned_receipts,
            batch_exhausted: batch_exhausted || secondary_exhausted,
        })
    }

    // The first pruner binds the policy, even on an empty queue. Recheck
    // under the same row lock before every destructive event transaction.
    async fn verify_event_retention_policy(&self) -> Result<()> {
        let txn = self.db.begin().await?;
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .await?;
        }
        self.lock_event_retention_policy(&txn).await?;
        txn.commit().await?;
        Ok(())
    }

    async fn lock_event_retention_policy(&self, txn: &DatabaseTransaction) -> Result<()> {
        let backend = txn.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => {
                // Reserve the eventual write mode before the row lock. An
                // already-bound policy is read-only, not a synthetic update.
                txn.execute_unprepared(
                    "LOCK TABLE outbox_event_retention_policy IN ROW EXCLUSIVE MODE",
                )
                .await?;
                let locked = txn
                    .query_one_raw(Statement::from_string(
                        backend,
                        "SELECT id FROM outbox_event_retention_policy WHERE id = 1 FOR UPDATE",
                    ))
                    .await?;
                if locked.is_none() {
                    return Err(Error::External(
                        "outbox event retention policy is missing".into(),
                    ));
                }
            }
            DatabaseBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE outbox_event_retention_policy SET delivered_retention_ms = delivered_retention_ms WHERE 1 = 0",
                ).await?;
            }
            _ => {
                return Err(Error::Validation(
                    "unsupported outbox retention backend".into(),
                ));
            }
        }
        let expected = self.expected_event_retention_policy();
        match Self::read_event_retention_policy(txn).await? {
            (None, None) => {
                let sql = match backend {
                    DatabaseBackend::Postgres => "UPDATE outbox_event_retention_policy SET delivered_retention_ms = $1, failed_retention_ms = $2 WHERE id = 1 AND delivered_retention_ms IS NULL",
                    DatabaseBackend::Sqlite => "UPDATE outbox_event_retention_policy SET delivered_retention_ms = ?, failed_retention_ms = ? WHERE id = 1 AND delivered_retention_ms IS NULL",
                    _ => return Err(Error::Validation("unsupported outbox retention backend".into())),
                };
                let changed = txn.execute_raw(Statement::from_sql_and_values(backend, sql,
                    [expected.0.into(), expected.1.into()])).await?;
                if changed.rows_affected() != 1 || Self::read_event_retention_policy(txn).await? != expected {
                    return Err(Error::External("outbox event retention policy binding failed".into()));
                }
            }
            stored if stored == expected => {}
            _ => return Err(Error::Validation("outbox event retention windows differ from durable policy; coordinated reconfiguration required".into())),
        }
        Ok(())
    }

    fn expected_event_retention_policy(&self) -> (Option<i64>, Option<i64>) {
        (
            Some(self.config.retention.num_milliseconds()),
            self.config
                .failed_retention
                .map(|window| window.num_milliseconds()),
        )
    }

    async fn read_event_retention_policy(
        txn: &DatabaseTransaction,
    ) -> Result<(Option<i64>, Option<i64>)> {
        let row = txn.query_one_raw(Statement::from_string(txn.get_database_backend(),
            "SELECT delivered_retention_ms, failed_retention_ms FROM outbox_event_retention_policy WHERE id = 1",
        )).await?.ok_or_else(|| Error::External("outbox event retention policy is missing".into()))?;
        Ok((
            row.try_get("", "delivered_retention_ms")?,
            row.try_get("", "failed_retention_ms")?,
        ))
    }

    // PostgreSQL's statement snapshot does not see an uncommitted new
    // subscription. A SHARE table lock conflicts with the registry writer's
    // ROW EXCLUSIVE lock, including inserts of previously absent keys. Take
    // it before the final DELETE, then use a fresh READ COMMITTED snapshot.
    // SQLite reserves its writer before the final clock check and DELETE.
    async fn begin_event_delete(&self) -> Result<DatabaseTransaction> {
        let txn = self.db.begin().await?;
        if self.db.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .await?;
        }
        // Policy -> consumer registry -> event and cascade relations -> rows.
        self.lock_event_retention_policy(&txn).await?;
        if self.db.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared("LOCK TABLE sys_event_consumers IN SHARE MODE NOWAIT")
                .await?;
            // Reserve the modes required by DELETE and its FK cascades
            // before locking candidates. SKIP LOCKED only applies to rows.
            txn.execute_unprepared(
                "LOCK TABLE sys_events, outbox_dispatch_attempts, outbox_delivery_checkpoints, sys_event_consumer_receipts, outbox_attempt_settlements, outbox_primary_attempts IN ROW EXCLUSIVE MODE NOWAIT",
            ).await?;
            txn.execute_unprepared(
                "LOCK TABLE outbox_event_identities, outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT",
            ).await?;
        } else if self.db.get_database_backend() == DatabaseBackend::Sqlite {
            txn.execute_unprepared("UPDATE sys_events SET claimed_at = claimed_at WHERE 1 = 0")
                .await?;
            let fk = txn
                .query_one_raw(Statement::from_string(
                    DatabaseBackend::Sqlite,
                    "PRAGMA foreign_keys",
                ))
                .await?
                .ok_or_else(|| {
                    Error::External("outbox retention requires SQLite foreign keys".into())
                })?;
            if fk.try_get::<i64>("", "foreign_keys")? != 1 {
                return Err(Error::External(
                    "outbox retention requires SQLite foreign keys".into(),
                ));
            }
        }
        Ok(txn)
    }

    /// Select the batch only after acquiring policy -> registry authority.
    /// PostgreSQL skips busy event rows rather than waiting while holding the
    /// shared fences. SQLite already owns the writer reservation.
    async fn prune_events(
        &self,
        status: SysEventStatus,
        age_column: entity::Column,
        window: chrono::Duration,
        horizon: chrono::DateTime<chrono::Utc>,
    ) -> Result<(u64, bool)> {
        let cutoff = horizon
            .checked_sub_signed(window)
            .ok_or_else(|| Error::Validation("outbox retention cutoff is out of range".into()))?;
        let txn = self.begin_event_delete().await?;
        let now = rustok_outbox_storage::database_now(&txn).await?;
        let cutoff =
            cutoff.min(now.checked_sub_signed(window).ok_or_else(|| {
                Error::Validation("outbox retention cutoff is out of range".into())
            })?);
        let backend = txn.get_database_backend();
        let candidates = entity::Entity::find()
            .select_only()
            .column(entity::Column::Id)
            .filter(entity::Column::Status.eq(status.clone()))
            .filter(entity::Column::ClaimedBy.is_null())
            .filter(entity::Column::ClaimedAt.is_null())
            .filter(age_column.is_not_null())
            .filter(retention_age_predicate(backend, age_column, cutoff)?)
            .filter(required_consumers_acknowledged_predicate(backend, now))
            .filter(no_open_dispatch_attempt_predicate())
            .limit(self.config.batch_size);
        let candidates = if backend == DatabaseBackend::Sqlite {
            candidates.order_by_asc(Expr::cust(retention_age_epoch(age_column)?))
        } else {
            candidates.order_by_asc(age_column)
        }
        .order_by_asc(entity::Column::Id);
        let candidates = if txn.get_database_backend() == DatabaseBackend::Postgres {
            candidates.lock_with_behavior(LockType::Update, LockBehavior::SkipLocked)
        } else {
            candidates
        };
        let candidate_ids = candidates.into_tuple::<uuid::Uuid>().all(&txn).await?;
        let batch_exhausted = candidate_ids.len() as u64 >= self.config.batch_size;
        if candidate_ids.is_empty() {
            txn.commit().await?;
            return Ok((0, false));
        }

        if txn.get_database_backend() == DatabaseBackend::Postgres {
            Self::lock_cascade_rows(&txn, &candidate_ids).await?;
        }
        // Recheck SQL time and all eligibility predicates after row admission.
        let now = rustok_outbox_storage::database_now(&txn).await?;
        let cutoff =
            cutoff.min(now.checked_sub_signed(window).ok_or_else(|| {
                Error::Validation("outbox retention cutoff is out of range".into())
            })?);
        let deleted = entity::Entity::delete_many()
            .filter(entity::Column::Id.is_in(candidate_ids.iter().copied()))
            .filter(entity::Column::Status.eq(status))
            .filter(entity::Column::ClaimedBy.is_null())
            .filter(entity::Column::ClaimedAt.is_null())
            .filter(age_column.is_not_null())
            .filter(retention_age_predicate(backend, age_column, cutoff)?)
            .filter(required_consumers_acknowledged_predicate(backend, now))
            .filter(no_open_dispatch_attempt_predicate())
            .exec(&txn)
            .await?
            .rows_affected;
        // Eligibility and source rows were admitted under the same fences.
        // Suppressed or rewritten deletion is not a successful short batch.
        if deleted != candidate_ids.len() as u64 {
            return Err(Error::External(
                "outbox retention batch deletion mismatch".into(),
            ));
        }
        Self::verify_pruned_history(&txn, &candidate_ids).await?;
        // A DELETE trigger (including a cascade) may rewrite the policy in
        // this very transaction despite the policy row lock.
        if Self::read_event_retention_policy(&txn).await? != self.expected_event_retention_policy()
        {
            return Err(Error::External(
                "outbox event retention policy changed during deletion".into(),
            ));
        }
        txn.commit().await?;
        Ok((deleted, batch_exhausted))
    }

    // Read back the exact admitted UUID set. Every dependent history must
    // be gone, while permanent publication identity must survive. This is
    // independent of affected-row counts and ordinary cascade guards.
    async fn verify_pruned_history(txn: &DatabaseTransaction, ids: &[uuid::Uuid]) -> Result<()> {
        let backend = txn.get_database_backend();
        // Keep bind counts portable and reads bounded on both backends.
        for chunk in ids.chunks(256) {
            let placeholders = (1..=chunk.len())
                .map(|i| match backend {
                    DatabaseBackend::Postgres => format!("${i}"),
                    _ => "?".to_owned(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            for (table, column) in [
                ("sys_events", "id"),
                ("outbox_dispatch_attempts", "event_id"),
                ("outbox_delivery_checkpoints", "event_id"),
                ("sys_event_consumer_receipts", "outbox_event_id"),
                ("outbox_attempt_settlements", "event_id"),
                ("outbox_primary_attempts", "event_id"),
            ] {
                let row = txn.query_one_raw(Statement::from_sql_and_values(backend,
                    format!("SELECT COUNT(*) AS remaining FROM {table} WHERE {column} IN ({placeholders})"),
                    chunk.iter().copied().map(sea_orm::Value::from),
                )).await?.ok_or_else(|| Error::External("outbox retention history readback unavailable".into()))?;
                if row.try_get::<i64>("", "remaining")? != 0 {
                    return Err(Error::External(format!(
                        "outbox retention left history in {table}"
                    )));
                }
            }
            let values: Vec<sea_orm::Value> = if backend == DatabaseBackend::Sqlite {
                chunk
                    .iter()
                    .map(|id| id.simple().to_string().into())
                    .collect()
            } else {
                chunk.iter().copied().map(sea_orm::Value::from).collect()
            };
            let row = txn.query_one_raw(Statement::from_sql_and_values(backend,
                format!("SELECT COUNT(*) AS remaining FROM outbox_event_identities WHERE event_id IN ({placeholders})"),
                values,
            )).await?.ok_or_else(|| Error::External("outbox retention identity readback unavailable".into()))?;
            if row.try_get::<i64>("", "remaining")? != chunk.len() as i64 {
                return Err(Error::External(
                    "outbox retention lost permanent event identity".into(),
                ));
            }
        }
        Ok(())
    }

    // The parent rows are locked, so canonical child insertion cannot race
    // this fresh READ COMMITTED scan. Prelock every existing FK child without
    // waiting; a contended child aborts the event batch before any deletion.
    async fn lock_cascade_rows(txn: &DatabaseTransaction, ids: &[uuid::Uuid]) -> Result<()> {
        let placeholders = (1..=ids.len())
            .map(|index| format!("${index}"))
            .collect::<Vec<_>>()
            .join(", ");
        for (table, parent_column) in [
            ("outbox_dispatch_attempts", "event_id"),
            ("outbox_delivery_checkpoints", "event_id"),
            ("sys_event_consumer_receipts", "outbox_event_id"),
            ("outbox_attempt_settlements", "event_id"),
            ("outbox_primary_attempts", "event_id"),
        ] {
            // Aggregate outside the locking subquery to avoid returning an
            // unbounded history to the worker. Values remain bound UUIDs.
            let sql = format!(
                "SELECT COUNT(*) FROM (SELECT 1 FROM {table} WHERE {parent_column} IN ({placeholders}) FOR UPDATE NOWAIT) AS locked_rows"
            );
            txn.query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                sql,
                ids.iter().copied().map(sea_orm::Value::from),
            ))
            .await?;
        }
        Ok(())
    }

    /// Prunes the two bounded histories that are disabled by default:
    /// dead-lettered events past their configured window and terminal
    /// owner-operation receipts past theirs.
    async fn prune_secondary(
        &self,
        horizon: chrono::DateTime<chrono::Utc>,
    ) -> Result<(u64, u64, bool)> {
        let mut batch_exhausted = false;
        let mut pruned_failed = 0;
        if let Some(failed_retention) = self.config.failed_retention {
            let (deleted, exhausted) = self
                .prune_events(
                    SysEventStatus::Failed,
                    entity::Column::CreatedAt,
                    failed_retention,
                    horizon,
                )
                .await?;
            pruned_failed = deleted;
            batch_exhausted = exhausted;
            if pruned_failed > 0 {
                tracing::info!(
                    pruned_failed_events = pruned_failed,
                    retention_seconds = failed_retention.num_seconds(),
                    "Pruned dead-lettered outbox events"
                );
            }
        }

        let mut pruned_receipts = 0;
        if let Some(receipt_retention) = self.config.receipt_retention {
            pruned_receipts = rustok_outbox_storage::idempotency::prune_terminal_receipts(
                &self.db,
                receipt_retention,
                self.config.batch_size,
            )
            .await
            .map_err(|error| Error::External(error.to_string()))?;
            if pruned_receipts > 0 {
                tracing::info!(
                    pruned_receipts,
                    retention_seconds = receipt_retention.num_seconds(),
                    "Pruned terminal owner-operation receipts"
                );
            }
            if pruned_receipts >= self.config.batch_size {
                batch_exhausted = true;
            }
        }

        Ok((pruned_failed, pruned_receipts, batch_exhausted))
    }
}

// Match the SQLite retention-age guard's parsed epoch instead of comparing
// timestamp text, which can sort an offset-bearing instant on the wrong side
// of the fixed pass horizon. PostgreSQL retains its indexed native comparison.
fn retention_age_epoch(column: entity::Column) -> Result<&'static str> {
    match column {
        entity::Column::DispatchedAt => {
            Ok("CAST(ROUND((julianday(dispatched_at) - 2440587.5) * 86400000) AS INTEGER)")
        }
        entity::Column::CreatedAt => {
            Ok("CAST(ROUND((julianday(created_at) - 2440587.5) * 86400000) AS INTEGER)")
        }
        _ => Err(Error::Validation(
            "invalid outbox retention age column".into(),
        )),
    }
}

fn retention_age_predicate(
    backend: DatabaseBackend,
    column: entity::Column,
    cutoff: chrono::DateTime<chrono::Utc>,
) -> Result<Condition> {
    if backend == DatabaseBackend::Sqlite {
        Ok(Condition::all().add(Expr::cust_with_values(
            format!("{} <= ?", retention_age_epoch(column)?),
            [sea_orm::Value::from(cutoff.timestamp_millis())],
        )))
    } else {
        Ok(Condition::all().add(column.lte(cutoff)))
    }
}

/// Returns the correlated predicate shared by the retention candidate scan
/// and the final delete, so a stale candidate cannot bypass a consumer hold.
pub(crate) fn no_open_dispatch_attempt_predicate() -> Expr {
    Expr::cust(
        "NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = sys_events.id AND state = 'open')",
    )
}

pub(crate) fn required_consumers_acknowledged_predicate(
    backend: DatabaseBackend,
    now: chrono::DateTime<chrono::Utc>,
) -> Expr {
    let (time_sql, time_value) =
        rustok_outbox_storage::consumers::receipt_time_predicate(backend, now);
    let route_scope = rustok_outbox_storage::consumers::subscription_route_predicate(
        "required_consumer.route_key",
        "sys_events.id",
        "outbox_delivery_checkpoints",
    );
    Expr::cust_with_values(
        format!(
            r#"
NOT EXISTS (
    SELECT 1
    FROM sys_event_consumers AS required_consumer
    WHERE required_consumer.event_type = sys_events.event_type
      AND {route_scope}
      AND NOT EXISTS (
          SELECT 1
          FROM sys_event_consumer_receipts
          WHERE sys_event_consumer_receipts.outbox_event_id = sys_events.id
            AND sys_event_consumer_receipts.consumer_key = required_consumer.consumer_key
            AND sys_event_consumer_receipts.event_type = required_consumer.event_type
            AND ({time_sql})
      )
)
"#
        ),
        [time_value],
    )
}

#[cfg(test)]
mod tests {
    use super::{OutboxRetention, OutboxRetentionConfig};
    use crate::entity::SysEventStatus;
    use chrono::Utc;
    use rustok_core::{EventTransport, generate_id};
    use sea_orm::{ActiveModelTrait, ConnectionTrait, Database, EntityTrait, Set};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use std::sync::Arc;

    async fn test_db() -> sea_orm::DatabaseConnection {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        crate::migration::SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("sys_events schema");
        db
    }

    async fn insert_event(db: &sea_orm::DatabaseConnection, status: SysEventStatus) -> uuid::Uuid {
        insert_event_at(
            db,
            status,
            rustok_outbox_storage::database_now(db)
                .await
                .expect("database clock"),
        )
        .await
    }

    async fn insert_event_at(
        db: &sea_orm::DatabaseConnection,
        status: SysEventStatus,
        created_at: chrono::DateTime<Utc>,
    ) -> uuid::Uuid {
        let id = generate_id();
        let tenant_id = generate_id();
        crate::entity::ActiveModel {
            id: Set(id),
            tenant_id: Set(Some(tenant_id)),
            event_type: Set("test.pruned".to_string()),
            schema_version: Set(1),
            payload: Set(serde_json::json!({"tenant_id": tenant_id.to_string()})),
            status: Set(SysEventStatus::Pending),
            retry_count: Set(0),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(created_at),
            dispatched_at: Set(None),
        }
        .insert(db)
        .await
        .expect("insert pristine pending sys_event");

        match status.clone() {
            SysEventStatus::Pending => {}
            SysEventStatus::Dispatched => {
                crate::OutboxTransport::new(db.clone())
                    .acknowledge(id)
                    .await
                    .expect("acknowledge fixture event");
            }
            SysEventStatus::Failed => {
                let relay = crate::OutboxRelay::new(
                    db.clone(),
                    Arc::new(crate::OutboxTransport::new(db.clone())),
                );
                assert_eq!(
                    relay
                        .process_pending_once(Some(1))
                        .await
                        .expect("DLQ fixture relay"),
                    1
                );
            }
        }
        let stored = crate::entity::Entity::find_by_id(id)
            .one(db)
            .await
            .expect("read fixture event")
            .expect("fixture exists");
        assert_eq!(stored.status, status);
        id
    }

    #[tokio::test]
    async fn prune_deletes_only_delivered_rows_older_than_the_window() {
        let db = test_db().await;
        let stale_created_at = Utc::now() - chrono::Duration::days(40);
        let failed = insert_event_at(&db, SysEventStatus::Failed, stale_created_at).await;
        let old_dispatched = insert_event(&db, SysEventStatus::Dispatched).await;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let fresh_dispatched = insert_event(&db, SysEventStatus::Dispatched).await;
        let pending = insert_event(&db, SysEventStatus::Pending).await;

        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(100),
            ..Default::default()
        });
        let report = retention.prune_once().await.expect("prune succeeds");

        assert_eq!(report.pruned, 1);
        assert!(!report.batch_exhausted);
        assert!(
            crate::entity::Entity::find_by_id(old_dispatched)
                .one(&db)
                .await
                .expect("query")
                .is_none()
        );
        for survivor in [fresh_dispatched, pending, failed] {
            assert!(
                crate::entity::Entity::find_by_id(survivor)
                    .one(&db)
                    .await
                    .expect("query")
                    .is_some(),
                "row {survivor} must survive retention"
            );
        }
    }

    #[tokio::test]
    async fn registered_consumers_hold_old_events_until_every_consumer_acknowledges() {
        let db = test_db().await;
        let event_id = insert_event(&db, SysEventStatus::Dispatched).await;
        let event_type = "test.pruned".to_string();
        let first = crate::OutboxConsumer::new(db.clone());
        let second = crate::OutboxConsumer::new(db.clone());
        first
            .register_required_event_types("consumer.one", std::slice::from_ref(&event_type))
            .await
            .expect("register first consumer");
        second
            .register_required_event_types("consumer.two", std::slice::from_ref(&event_type))
            .await
            .expect("register second consumer");

        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        });
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        assert_eq!(retention.prune_once().await.expect("held prune").pruned, 0);

        first
            .acknowledge_existing("consumer.one", event_id)
            .await
            .expect("first consumer acknowledgement");
        assert_eq!(
            retention
                .prune_once()
                .await
                .expect("partially acknowledged prune")
                .pruned,
            0
        );

        second
            .acknowledge_existing("consumer.two", event_id)
            .await
            .expect("second consumer acknowledgement");
        assert_eq!(
            retention
                .prune_once()
                .await
                .expect("fully acknowledged prune")
                .pruned,
            1
        );
        assert!(
            crate::entity::Entity::find_by_id(event_id)
                .one(&db)
                .await
                .expect("query")
                .is_none(),
            "the canonical event becomes eligible only after every required consumer acknowledges"
        );
    }

    #[tokio::test]
    async fn invalid_ack_time_blocks_retention_and_retirement() {
        let db = test_db().await;
        rustok_outbox_storage::migration::drop_outbox_ack_time_integrity(&SchemaManager::new(&db))
            .await
            .unwrap();
        let event_id = insert_event(&db, SysEventStatus::Dispatched).await;
        let consumer = crate::OutboxConsumer::new(db.clone());
        for (key, timestamp) in [
            ("consumer.past", "2000-01-01T00:00:00+00:00"),
            ("consumer.future", "2099-01-01T00:00:00+00:00"),
        ] {
            consumer
                .register_required_event_types(key, &["test.pruned".to_string()])
                .await
                .unwrap();
            db.execute_unprepared(&format!(
                "INSERT INTO sys_event_consumer_receipts
                 (outbox_event_id, consumer_key, event_type, acknowledged_at)
                 SELECT id, '{key}', event_type, '{timestamp}' FROM sys_events",
            ))
            .await
            .unwrap();
            assert!(consumer.retire_if_drained(key).await.is_err());
        }
        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        });
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        assert_eq!(retention.prune_once().await.unwrap().pruned, 0);
        assert!(
            crate::entity::Entity::find_by_id(event_id)
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn failed_rows_are_pruned_only_when_a_failed_window_is_configured() {
        let db = test_db().await;
        let stale = Utc::now() - chrono::Duration::days(40);

        db.execute_unprepared(
            "CREATE TRIGGER reject_synthetic_retention_update BEFORE UPDATE ON outbox_event_retention_policy
             WHEN NEW.delivered_retention_ms IS OLD.delivered_retention_ms
              AND NEW.failed_retention_ms IS OLD.failed_retention_ms
             BEGIN SELECT RAISE(ABORT, 'synthetic retention update'); END",
        ).await.unwrap();

        // Default configuration never touches the DLQ.
        // Failed retention is measured from immutable creation time.
        let failed = insert_event_at(&db, SysEventStatus::Failed, stale).await;
        let retention = OutboxRetention::new(db.clone());
        let report = retention.prune_once().await.expect("default prune");
        assert_eq!(report.pruned_failed, 0);
        assert!(
            crate::entity::Entity::find_by_id(failed)
                .one(&db)
                .await
                .expect("query")
                .is_some()
        );

        // A conflicting worker cannot silently enable DLQ pruning.
        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            failed_retention: Some(chrono::Duration::days(30)),
            ..Default::default()
        });
        assert!(retention.prune_once().await.is_err());
        assert!(
            db.execute_unprepared("DELETE FROM sys_events")
                .await
                .is_err()
        );
        // Explicit coordinated operator reconfiguration of the bound policy.
        db.execute_unprepared("UPDATE outbox_event_retention_policy SET failed_retention_ms = 2592000000 WHERE id = 1")
            .await.expect("enable DLQ retention");
        assert!(OutboxRetention::new(db.clone()).prune_once().await.is_err());
        let consumer = crate::OutboxConsumer::new(db.clone());
        consumer
            .register_required_event_types("consumer.dlq", &["test.pruned".to_string()])
            .await
            .expect("register durable consumer");
        let held = retention.prune_once().await.expect("held failed prune");
        assert_eq!(held.pruned_failed, 0);
        assert!(!held.batch_exhausted);
        assert!(
            crate::entity::Entity::find_by_id(failed)
                .one(&db)
                .await
                .expect("query")
                .is_some()
        );
        consumer
            .acknowledge_existing("consumer.dlq", failed)
            .await
            .expect("terminal consumer receipt");
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_policy_on_event_delete AFTER DELETE ON sys_events
             BEGIN UPDATE outbox_event_retention_policy SET failed_retention_ms = 1 WHERE id = 1; END",
        ).await.unwrap();
        assert!(retention.prune_once().await.is_err());
        assert!(
            crate::entity::Entity::find_by_id(failed)
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
        db.execute_unprepared("DROP TRIGGER rewrite_policy_on_event_delete")
            .await
            .unwrap();
        // The policy mutation and source/receipt cascades must have rolled back.
        let report = retention.prune_once().await.expect("failed prune");
        assert_eq!(report.pruned_failed, 1);
        assert!(
            crate::entity::Entity::find_by_id(failed)
                .one(&db)
                .await
                .expect("query")
                .is_none()
        );
    }

    #[tokio::test]
    async fn suppressed_retention_delete_rolls_back_the_entire_batch_and_ack_history() {
        let db = test_db().await;
        let consumer = crate::OutboxConsumer::new(db.clone());
        consumer
            .register_required_event_types("consumer.retention", &["test.pruned".to_string()])
            .await
            .unwrap();
        let first = insert_event(&db, SysEventStatus::Dispatched).await;
        let second = insert_event(&db, SysEventStatus::Dispatched).await;
        for id in [first, second] {
            consumer
                .acknowledge_existing("consumer.retention", id)
                .await
                .unwrap();
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            batch_size: 2,
            ..Default::default()
        });
        db.execute_unprepared(
            "CREATE TRIGGER suppress_one_retention_delete BEFORE DELETE ON sys_events
             WHEN OLD.id = (SELECT id FROM sys_events ORDER BY id DESC LIMIT 1)
             BEGIN SELECT RAISE(IGNORE); END",
        )
        .await
        .unwrap();
        assert!(retention.prune_once().await.is_err());
        for id in [first, second] {
            assert!(
                crate::entity::Entity::find_by_id(id)
                    .one(&db)
                    .await
                    .unwrap()
                    .is_some()
            );
        }
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM sys_event_consumer_receipts",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "count").unwrap(), 2);
        db.execute_unprepared("DROP TRIGGER suppress_one_retention_delete")
            .await
            .unwrap();
        assert_eq!(retention.prune_once().await.unwrap().pruned, 2);
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DatabaseBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM outbox_event_identities",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "count").unwrap(), 2);
    }

    #[tokio::test]
    async fn sqlite_retention_age_uses_the_instant_not_timestamp_text() {
        use sea_orm::QueryFilter;
        let db = test_db().await;
        let id = insert_event(&db, SysEventStatus::Dispatched).await;
        let row = crate::entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let instant = row.dispatched_at.unwrap();
        // Inject an alternate spelling of the same instant, independently
        // of the event-state guard. The age and retention guards stay on.
        db.execute_unprepared("DROP TRIGGER outbox_event_state_update_guard")
            .await
            .unwrap();
        db.execute_raw(sea_orm::Statement::from_sql_and_values(sea_orm::DatabaseBackend::Sqlite,
            "UPDATE sys_events SET dispatched_at = strftime('%Y-%m-%dT%H:%M:%f', dispatched_at, '-12 hours') || '-12:00' WHERE id = ?",
            [id.into()])).await.unwrap();
        let query = || crate::entity::Entity::find_by_id(id);
        let predicate = |cutoff| {
            super::retention_age_predicate(
                sea_orm::DatabaseBackend::Sqlite,
                crate::entity::Column::DispatchedAt,
                cutoff,
            )
            .unwrap()
        };
        assert!(
            query()
                .filter(predicate(instant - chrono::Duration::milliseconds(1)))
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            query()
                .filter(predicate(instant))
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn prune_bounds_each_run_and_reports_the_remaining_batch() {
        let db = test_db().await;
        for _ in 0..3 {
            insert_event(&db, SysEventStatus::Dispatched).await;
        }
        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            batch_size: 2,
            ..Default::default()
        });
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let first = retention.prune_once().await.expect("first prune");
        assert_eq!(first.pruned, 2);
        assert!(first.batch_exhausted);

        let second = retention.prune_once().await.expect("second prune");
        assert_eq!(second.pruned, 1);
        assert!(!second.batch_exhausted);

        let third = retention.prune_once().await.expect("third prune");
        assert_eq!(third.pruned, 0);
    }

    #[tokio::test]
    async fn invalid_configuration_is_rejected_before_any_delete() {
        let db = test_db().await;
        let survivor = insert_event(&db, SysEventStatus::Dispatched).await;

        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::zero(),
            batch_size: 10,
            ..Default::default()
        });
        assert!(retention.prune_once().await.is_err());
        assert!(
            crate::entity::Entity::find_by_id(survivor)
                .one(&db)
                .await
                .expect("query")
                .is_some()
        );
    }

    #[test]
    fn retention_batch_size_has_a_hard_upper_bound() {
        let mut config = OutboxRetentionConfig {
            batch_size: rustok_outbox_storage::MAX_RETENTION_BATCH_SIZE,
            ..OutboxRetentionConfig::default()
        };
        assert!(config.validate().is_ok());
        config.batch_size += 1;
        assert!(config.validate().is_err());
        config.batch_size = 0;
        assert!(config.validate().is_err());
    }

    // The table shape a pruner depends on: the migration must create the index
    // the retention scan reads through, otherwise every run sorts `sys_events`.
    #[tokio::test]
    async fn migration_creates_the_retention_index() {
        let db = test_db().await;
        let indexes: Vec<String> = db
            .query_all_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'sys_events'"
                    .to_string(),
            ))
            .await
            .expect("index list")
            .into_iter()
            .filter_map(|row| row.try_get::<String>("", "name").ok())
            .collect();
        assert!(
            indexes
                .iter()
                .any(|name| name == "idx_sys_events_pending_created_at"),
            "claim index missing from {indexes:?}"
        );
        assert!(
            indexes
                .iter()
                .any(|name| name == "idx_sys_events_dispatched_at"),
            "retention index missing from {indexes:?}"
        );
    }
}
