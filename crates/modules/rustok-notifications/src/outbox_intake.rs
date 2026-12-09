use std::sync::Arc;

use crate::NotificationSourceEventRef;
use rustok_core::events::{MAX_SQL_EVENT_INTAKE_BATCH_SIZE, SqlEventIntakeSource};
pub use rustok_core::events::{
    SqlEventIntakeCursor as NotificationOutboxIntakeCursor,
    SqlEventIntakePage as NotificationOutboxIntakePage,
};
use chrono::{DateTime, FixedOffset, Utc};
use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait, Statement,
    TransactionTrait,
    sea_query::OnConflict,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::entities::source_inbox;
use crate::error::{NotificationError, NotificationResult};
use crate::model::NotificationSourceInboxStatus;

pub const DEFAULT_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE: usize = 32;
pub const MAX_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE: usize = MAX_SQL_EVENT_INTAKE_BATCH_SIZE;

mod intake_receipt {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "notification_outbox_intake_receipts")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub outbox_event_id: Uuid,
        pub tenant_id: Uuid,
        pub event_type: String,
        pub source_slug: String,
        pub source_event_id: Uuid,
        pub source_revision: i64,
        pub source_inbox_id: Uuid,
        pub created_at: DateTimeWithTimeZone,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

mod intake_rejection {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "notification_outbox_intake_rejections")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub outbox_event_id: Uuid,
        pub event_type: String,
        pub schema_version: i16,
        pub error_code: String,
        pub created_at: DateTimeWithTimeZone,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotificationOutboxEnvelopeRecord {
    pub outbox_event_id: Uuid,
    pub event_type: String,
    pub schema_version: i16,
    pub payload: serde_json::Value,
}

/// Decoded source facts and an optional former ID for this exact source revision.
/// The previous ID is used only to find existing evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotificationIntakeSource {
    current: NotificationSourceEventRef,
    previous_id: Option<Uuid>,
}

impl NotificationIntakeSource {
    pub fn with_previous_id(mut self, previous_id: Uuid) -> NotificationResult<Self> {
        if previous_id.is_nil() || previous_id == self.current.event_id() {
            return Err(NotificationError::InvalidEvent);
        }
        self.previous_id = Some(previous_id);
        Ok(self)
    }

    pub fn into_current(self) -> NotificationSourceEventRef {
        self.current
    }

    fn matches_id(&self, id: Uuid) -> bool {
        id == self.current.event_id() || self.previous_id == Some(id)
    }
}

impl From<NotificationSourceEventRef> for NotificationIntakeSource {
    fn from(current: NotificationSourceEventRef) -> Self {
        Self {
            current,
            previous_id: None,
        }
    }
}

pub trait NotificationOutboxEnvelopeDecoder: Send + Sync {
    fn decode(
        &self,
        envelope: &NotificationOutboxEnvelopeRecord,
    ) -> NotificationResult<NotificationSourceEventRef>;

    fn decode_source(
        &self,
        envelope: &NotificationOutboxEnvelopeRecord,
    ) -> NotificationResult<NotificationIntakeSource> {
        self.decode(envelope).map(Into::into)
    }

    /// Event types this decoder claims out of the shared outbox.
    ///
    /// The intake pre-filter consumes this list instead of knowing any module's
    /// event vocabulary, so a source module extends its notification types in its
    /// own owner crate plus host wiring. An empty list claims every committed
    /// outbox row: selecting nothing and then rejecting a foreign row would write
    /// a permanent rejection for another source's event.
    fn accepted_event_types(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Owner port for atomically acknowledging a terminal notification intake
/// receipt in the canonical Outbox retention ledger.
#[async_trait::async_trait]
pub trait NotificationOutboxIntakeReceiptPort: Send + Sync {
    async fn acknowledge_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        consumer_key: &str,
        outbox_event_id: Uuid,
        event_type: &str,
    ) -> NotificationResult<()>;
}

#[derive(Clone)]
struct ReceiptPortBinding {
    consumer_key: String,
    port: Arc<dyn NotificationOutboxIntakeReceiptPort>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationOutboxIntakeResult {
    pub outbox_event_id: Uuid,
    pub source_inbox_id: Uuid,
    pub source_slug: String,
    pub event_type: String,
    pub source_revision: i64,
    pub replayed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationOutboxIntakeRejection {
    pub outbox_event_id: Uuid,
    pub event_type: String,
    pub schema_version: i16,
    pub error_code: String,
    pub replayed: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum NotificationOutboxIntakeOutcome {
    Accepted(NotificationOutboxIntakeResult),
    Rejected(NotificationOutboxIntakeRejection),
}

impl NotificationOutboxIntakeOutcome {
    pub const fn replayed(&self) -> bool {
        match self {
            Self::Accepted(result) => result.replayed,
            Self::Rejected(result) => result.replayed,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationOutboxIntakeFailure {
    pub outbox_event_id: Uuid,
    pub error_code: String,
    pub retryable: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct NotificationOutboxIntakeBatchResult {
    pub selected: usize,
    pub accepted: usize,
    pub rejected: usize,
    pub replayed: usize,
    pub failures: Vec<NotificationOutboxIntakeFailure>,
}

#[derive(Clone)]
pub struct NotificationOutboxIntakeWorker {
    intake: NotificationEventIntake,
    source: Arc<dyn SqlEventIntakeSource>,
    decoder: Arc<dyn NotificationOutboxEnvelopeDecoder>,
    batch_size: usize,
    receipt_port: Option<ReceiptPortBinding>,
}

impl std::fmt::Debug for NotificationOutboxIntakeWorker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NotificationOutboxIntakeWorker")
            .field("batch_size", &self.batch_size)
            .field(
                "receipt_acknowledgements_enabled",
                &self.receipt_port.is_some(),
            )
            .finish_non_exhaustive()
    }
}

impl NotificationOutboxIntakeWorker {
    pub fn new(
        db: DatabaseConnection,
        source: Arc<dyn SqlEventIntakeSource>,
        decoder: Arc<dyn NotificationOutboxEnvelopeDecoder>,
        batch_size: usize,
    ) -> NotificationResult<Self> {
        if !(1..=MAX_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE).contains(&batch_size) {
            return Err(NotificationError::Validation(format!(
                "outbox intake batch size must contain between 1 and {MAX_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE} items"
            )));
        }
        Ok(Self {
            intake: NotificationEventIntake::new(db),
            source,
            decoder,
            batch_size,
            receipt_port: None,
        })
    }

    pub fn batch_size(&self) -> usize {
        self.batch_size
    }

    pub fn with_receipt_port(
        mut self,
        consumer_key: impl Into<String>,
        port: Arc<dyn NotificationOutboxIntakeReceiptPort>,
    ) -> NotificationResult<Self> {
        let consumer_key = consumer_key.into();
        if consumer_key.trim().is_empty()
            || consumer_key.trim() != consumer_key
            || consumer_key.len() > 128
        {
            return Err(NotificationError::Validation(
                "outbox consumer key must contain 1 to 128 unpadded bytes".to_string(),
            ));
        }
        self.receipt_port = Some(ReceiptPortBinding { consumer_key, port });
        Ok(self)
    }

    /// Selects one stable bounded page of committed supported outbox envelopes
    /// that have neither an accepted receipt nor a permanent rejection record.
    pub async fn pending_outbox_event_ids(&self) -> NotificationResult<Vec<Uuid>> {
        Ok(self.pending_outbox_page_after(None).await?.event_ids)
    }

    /// Visit bounded pages in the canonical created_at/id order. Selection
    /// does not acknowledge anything: failures remain pending on the next
    /// wrap, but a persistent failed prefix cannot monopolize the scan.
    pub async fn pending_outbox_page_after(
        &self,
        after: Option<&NotificationOutboxIntakeCursor>,
    ) -> NotificationResult<NotificationOutboxIntakePage> {
        let receipts = intake_receipt::Entity::find()
            .select_only()
            .column(intake_receipt::Column::OutboxEventId)
            .into_query();
        let rejections = intake_rejection::Entity::find()
            .select_only()
            .column(intake_rejection::Column::OutboxEventId)
            .into_query();
        self.source
            .pending_page(
                self.decoder.accepted_event_types(),
                vec![receipts, rejections],
                after,
                self.batch_size,
            )
            .await
            .map_err(NotificationError::Database)
    }

    /// Returns a stable keyset page of already-terminal owner receipts. The
    /// server uses this during cutover to backfill generic Outbox acknowledgements
    /// before the retention worker starts.
    pub async fn terminal_outbox_event_ids_after(
        &self,
        after: Option<Uuid>,
        limit: usize,
    ) -> NotificationResult<Vec<Uuid>> {
        if !(1..=MAX_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE).contains(&limit) {
            return Err(NotificationError::Validation(format!(
                "terminal receipt page size must contain between 1 and {MAX_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE} items"
            )));
        }
        let mut accepted = intake_receipt::Entity::find()
            .select_only()
            .column(intake_receipt::Column::OutboxEventId);
        let mut rejected = intake_rejection::Entity::find()
            .select_only()
            .column(intake_rejection::Column::OutboxEventId);
        if let Some(cursor) = after {
            accepted = accepted.filter(intake_receipt::Column::OutboxEventId.gt(cursor));
            rejected = rejected.filter(intake_rejection::Column::OutboxEventId.gt(cursor));
        }
        let mut ids = accepted
            .order_by_asc(intake_receipt::Column::OutboxEventId)
            .limit(limit as u64)
            .into_tuple::<Uuid>()
            .all(&self.intake.db)
            .await?;
        ids.extend(
            rejected
                .order_by_asc(intake_rejection::Column::OutboxEventId)
                .limit(limit as u64)
                .into_tuple::<Uuid>()
                .all(&self.intake.db)
                .await?,
        );
        ids.sort_unstable();
        ids.dedup();
        ids.truncate(limit);
        Ok(ids)
    }

    pub async fn process_outbox_event(
        &self,
        outbox_event_id: Uuid,
    ) -> NotificationResult<NotificationOutboxIntakeOutcome> {
        if outbox_event_id.is_nil() {
            return Err(NotificationError::Validation(
                "outbox event id cannot be nil".to_string(),
            ));
        }
        let txn = self.intake.begin_event(outbox_event_id).await?;
        // The Events source adapter holds the original source-row fence in
        // this transaction; Notifications owns the terminal outcome fence.
        let row = self
            .source
            .lock_committed_event(&txn, outbox_event_id)
            .await?
            .ok_or(NotificationError::InvalidEvent)?;
        if row.id != outbox_event_id {
            return Err(NotificationError::SourceIdentityConflict);
        }
        let envelope = NotificationOutboxEnvelopeRecord {
            outbox_event_id: row.id,
            event_type: row.event_type.clone(),
            schema_version: row.schema_version,
            payload: row.payload,
        };
        let claims = self.decoder.accepted_event_types();
        if !claims.is_empty() && !claims.contains(&row.event_type) {
            return Err(NotificationError::SourceIdentityConflict);
        }
        let identity = IntakeEventIdentity {
            id: outbox_event_id,
            event_type: &row.event_type,
            schema_version: row.schema_version,
        };
        let outcome = self
            .intake
            .process_in_transaction(&txn, identity, || self.decoder.decode_source(&envelope))
            .await?;
        self.acknowledge_outbox_event_in_transaction(&txn, outbox_event_id, &row.event_type)
            .await?;
        txn.commit().await?;
        Ok(outcome)
    }

    pub async fn process_next_batch(
        &self,
    ) -> NotificationResult<NotificationOutboxIntakeBatchResult> {
        let event_ids = self.pending_outbox_event_ids().await?;
        let mut result = NotificationOutboxIntakeBatchResult {
            selected: event_ids.len(),
            ..NotificationOutboxIntakeBatchResult::default()
        };
        for outbox_event_id in event_ids {
            match self.process_outbox_event(outbox_event_id).await {
                Ok(NotificationOutboxIntakeOutcome::Accepted(outcome)) => {
                    result.accepted += 1;
                    if outcome.replayed {
                        result.replayed += 1;
                    }
                }
                Ok(NotificationOutboxIntakeOutcome::Rejected(outcome)) => {
                    result.rejected += 1;
                    if outcome.replayed {
                        result.replayed += 1;
                    }
                }
                Err(error) => result.failures.push(NotificationOutboxIntakeFailure {
                    outbox_event_id,
                    error_code: error.stable_code().to_string(),
                    retryable: error.is_retryable(),
                }),
            }
        }
        Ok(result)
    }

    async fn acknowledge_outbox_event_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        outbox_event_id: Uuid,
        event_type: &str,
    ) -> NotificationResult<()> {
        if let Some(binding) = &self.receipt_port {
            binding
                .port
                .acknowledge_in_transaction(
                    transaction,
                    &binding.consumer_key,
                    outbox_event_id,
                    event_type,
                )
                .await?;
        }
        Ok(())
    }
}

/// Persists the Notifications inbox and terminal intake evidence for a delivered envelope.
/// The caller acknowledges its transport after this transaction commits.
#[derive(Clone)]
pub struct NotificationEventIntake {
    db: DatabaseConnection,
}

#[derive(Clone, Copy)]
struct IntakeEventIdentity<'a> {
    id: Uuid,
    event_type: &'a str,
    schema_version: i16,
}

impl NotificationEventIntake {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Accepts an event claimed by the caller's subscription. Decode failures
    /// enter the same terminal or retryable handling as accepted source facts.
    pub async fn process_event(
        &self,
        event_id: Uuid,
        event_type: &str,
        schema_version: i16,
        decoded: NotificationResult<NotificationSourceEventRef>,
    ) -> NotificationResult<NotificationOutboxIntakeOutcome> {
        self.process_source_event(
            event_id,
            event_type,
            schema_version,
            decoded.map(Into::into),
        )
        .await
    }

    /// Accepts source facts including a prior ID for replay of persisted evidence.
    pub async fn process_source_event(
        &self,
        event_id: Uuid,
        event_type: &str,
        schema_version: i16,
        decoded: NotificationResult<NotificationIntakeSource>,
    ) -> NotificationResult<NotificationOutboxIntakeOutcome> {
        let txn = self.begin_event(event_id).await?;
        let identity = IntakeEventIdentity {
            id: event_id,
            event_type,
            schema_version,
        };
        let outcome = self
            .process_in_transaction(&txn, identity, || decoded)
            .await?;
        txn.commit().await?;
        Ok(outcome)
    }

    async fn begin_event(&self, event_id: Uuid) -> NotificationResult<DatabaseTransaction> {
        if event_id.is_nil() {
            return Err(NotificationError::InvalidEvent);
        }
        let txn = self.db.begin().await?;
        match txn.get_database_backend() {
            DatabaseBackend::Postgres => {
                txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                    .await?;
                // Acquire the same event lock as the terminal outcome triggers, before reading.
                let lock = txn
                    .query_one_raw(Statement::from_sql_and_values(
                        DatabaseBackend::Postgres,
                        "SELECT pg_catalog.pg_try_advisory_xact_lock(
                            pg_catalog.hashtextextended($1::uuid::text, 0)
                         ) AS acquired",
                        [event_id.into()],
                    ))
                    .await?
                    .ok_or(NotificationError::LeaseUnavailable)?;
                if !lock.try_get::<bool>("", "acquired")? {
                    return Err(NotificationError::LeaseUnavailable);
                }
            }
            DatabaseBackend::Sqlite => {
                // Reserve the SQLite writer before reading either terminal table.
                txn.execute_unprepared(
                    "UPDATE notification_outbox_intake_receipts SET event_type = event_type WHERE 1 = 0",
                )
                .await?;
            }
            _ => {
                return Err(NotificationError::Database(sea_orm::DbErr::Custom(
                    "unsupported notification intake database".into(),
                )));
            }
        }
        Ok(txn)
    }

    async fn process_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        identity: IntakeEventIdentity<'_>,
        decode: impl FnOnce() -> NotificationResult<NotificationIntakeSource>,
    ) -> NotificationResult<NotificationOutboxIntakeOutcome> {
        let outbox_event_id = identity.id;
        let accepted = intake_receipt::Entity::find_by_id(outbox_event_id)
            .one(txn)
            .await?;
        let rejected = intake_rejection::Entity::find_by_id(outbox_event_id)
            .one(txn)
            .await?;
        let outcome = match (accepted, rejected) {
            (Some(_), Some(_)) => return Err(NotificationError::SourceIdentityConflict),
            (Some(existing), None) => {
                let source_event =
                    decode().map_err(|_| NotificationError::SourceIdentityConflict)?;
                if source_event.current.event_type().as_str() != identity.event_type {
                    return Err(NotificationError::SourceIdentityConflict);
                }
                ensure_receipt_identity(&existing, outbox_event_id, &source_event)?;
                NotificationOutboxIntakeOutcome::Accepted(intake_result(existing, true))
            }
            (None, Some(existing)) => {
                ensure_rejection_matches_event(&existing, identity)?;
                NotificationOutboxIntakeOutcome::Rejected(rejection_result(existing, true))
            }
            (None, None) => {
                match decode() {
                    Ok(source_event) => {
                        // A decoder cannot silently acknowledge a different
                        // event type under the source UUID, even without an
                        // attached generic receipt port.
                        if source_event.current.event_type().as_str() != identity.event_type {
                            return Err(NotificationError::SourceIdentityConflict);
                        }
                        // Preserve the outer source fence if acceptance fails
                        // permanently after a partial owner write.
                        let acceptance = txn.begin().await?;
                        match self
                            .accept_decoded(&acceptance, outbox_event_id, source_event)
                            .await
                        {
                            Ok(result) => {
                                acceptance.commit().await?;
                                NotificationOutboxIntakeOutcome::Accepted(result)
                            }
                            Err(error) => {
                                acceptance.rollback().await?;
                                if error.is_retryable() {
                                    return Err(error);
                                }
                                self.persist_rejection(txn, identity, &error).await?
                            }
                        }
                    }
                    Err(error) if error.is_retryable() => return Err(error),
                    Err(error) => self.persist_rejection(txn, identity, &error).await?,
                }
            }
        };
        Ok(outcome)
    }

    // Called only under the source fence, after both terminal lookups.
    async fn accept_decoded(
        &self,
        txn: &DatabaseTransaction,
        outbox_event_id: Uuid,
        source: NotificationIntakeSource,
    ) -> NotificationResult<NotificationOutboxIntakeResult> {
        let source_event = &source.current;
        let source_revision = source_revision_i64(source_event)?;
        if let Some(previous_id) = source.previous_id
            && let Some(inbox) = source_inbox_for(source_event, previous_id)
                .filter(source_inbox::Column::SourceRevision.eq(source_revision))
                .one(txn)
                .await?
        {
            return self
                .record_acceptance(txn, outbox_event_id, &source, inbox)
                .await;
        }
        let timestamp = now();
        source_inbox::Entity::insert(source_inbox::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(source_event.tenant_id()),
            source_slug: Set(source_event.source().as_str().to_string()),
            source_event_id: Set(source_event.event_id()),
            source_revision: Set(source_revision),
            event_type: Set(source_event.event_type().as_str().to_string()),
            status: Set(NotificationSourceInboxStatus::Pending),
            attempt_count: Set(0),
            next_attempt_at: Set(None),
            lease_owner: Set(None),
            lease_expires_at: Set(None),
            fanout_job_id: Set(None),
            last_error_code: Set(None),
            last_error_message: Set(None),
            completed_at: Set(None),
            created_at: Set(timestamp),
            updated_at: Set(timestamp),
        })
        .on_conflict(
            OnConflict::columns([
                source_inbox::Column::TenantId,
                source_inbox::Column::SourceSlug,
                source_inbox::Column::SourceEventId,
            ])
            .do_nothing()
            .to_owned(),
        )
        .exec_without_returning(txn)
        .await?;

        let inbox = source_inbox_for(source_event, source_event.event_id())
            .one(txn)
            .await?
            .ok_or(NotificationError::InvalidEvent)?;
        self.record_acceptance(txn, outbox_event_id, &source, inbox)
            .await
    }

    async fn record_acceptance(
        &self,
        txn: &DatabaseTransaction,
        event_id: Uuid,
        source: &NotificationIntakeSource,
        inbox: source_inbox::Model,
    ) -> NotificationResult<NotificationOutboxIntakeResult> {
        let event = &source.current;
        ensure_intake_inbox_identity(&inbox, source)?;
        intake_receipt::Entity::insert(intake_receipt::ActiveModel {
            outbox_event_id: Set(event_id),
            tenant_id: Set(event.tenant_id()),
            event_type: Set(event.event_type().as_str().to_string()),
            source_slug: Set(event.source().as_str().to_string()),
            source_event_id: Set(inbox.source_event_id),
            source_revision: Set(inbox.source_revision),
            source_inbox_id: Set(inbox.id),
            created_at: Set(now()),
        })
        .on_conflict(
            OnConflict::column(intake_receipt::Column::OutboxEventId)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(txn)
        .await?;

        let receipt = intake_receipt::Entity::find_by_id(event_id)
            .one(txn)
            .await?
            .ok_or(NotificationError::InvalidEvent)?;
        ensure_receipt_identity(&receipt, event_id, source)?;
        if receipt.source_inbox_id != inbox.id {
            return Err(NotificationError::SourceIdentityConflict);
        }
        Ok(intake_result(receipt, false))
    }

    async fn persist_rejection(
        &self,
        txn: &DatabaseTransaction,
        identity: IntakeEventIdentity<'_>,
        error: &NotificationError,
    ) -> NotificationResult<NotificationOutboxIntakeOutcome> {
        debug_assert!(!error.is_retryable());
        intake_rejection::Entity::insert(intake_rejection::ActiveModel {
            outbox_event_id: Set(identity.id),
            event_type: Set(identity.event_type.to_owned()),
            schema_version: Set(identity.schema_version),
            error_code: Set(error.stable_code().to_string()),
            created_at: Set(now()),
        })
        .on_conflict(
            OnConflict::column(intake_rejection::Column::OutboxEventId)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(txn)
        .await?;

        let rejection = intake_rejection::Entity::find_by_id(identity.id)
            .one(txn)
            .await?
            .ok_or(NotificationError::InvalidEvent)?;
        ensure_rejection_matches_event(&rejection, identity)?;
        Ok(NotificationOutboxIntakeOutcome::Rejected(rejection_result(
            rejection, false,
        )))
    }
}

fn source_revision_i64(event: &NotificationSourceEventRef) -> NotificationResult<i64> {
    i64::try_from(event.source_revision()).map_err(|_| NotificationError::InvalidEvent)
}

fn source_inbox_for(
    source: &NotificationSourceEventRef,
    id: Uuid,
) -> sea_orm::Select<source_inbox::Entity> {
    source_inbox::Entity::find()
        .filter(source_inbox::Column::TenantId.eq(source.tenant_id()))
        .filter(source_inbox::Column::SourceSlug.eq(source.source().as_str()))
        .filter(source_inbox::Column::SourceEventId.eq(id))
}

fn ensure_intake_inbox_identity(
    inbox: &source_inbox::Model,
    source: &NotificationIntakeSource,
) -> NotificationResult<()> {
    let event = &source.current;
    if inbox.tenant_id != event.tenant_id()
        || inbox.source_slug != event.source().as_str()
        || !source.matches_id(inbox.source_event_id)
        || inbox.event_type != event.event_type().as_str()
        || inbox.source_revision != source_revision_i64(event)?
    {
        return Err(NotificationError::SourceIdentityConflict);
    }
    Ok(())
}

fn ensure_receipt_identity(
    receipt: &intake_receipt::Model,
    outbox_event_id: Uuid,
    source: &NotificationIntakeSource,
) -> NotificationResult<()> {
    let event = &source.current;
    if receipt.outbox_event_id != outbox_event_id
        || receipt.tenant_id != event.tenant_id()
        || receipt.event_type != event.event_type().as_str()
        || receipt.source_slug != event.source().as_str()
        || !source.matches_id(receipt.source_event_id)
        || receipt.source_revision != source_revision_i64(event)?
    {
        return Err(NotificationError::SourceIdentityConflict);
    }
    Ok(())
}

fn ensure_rejection_matches_event(
    rejection: &intake_rejection::Model,
    identity: IntakeEventIdentity<'_>,
) -> NotificationResult<()> {
    if rejection.outbox_event_id != identity.id
        || rejection.event_type != identity.event_type
        || rejection.schema_version != identity.schema_version
    {
        return Err(NotificationError::SourceIdentityConflict);
    }
    Ok(())
}

fn intake_result(receipt: intake_receipt::Model, replayed: bool) -> NotificationOutboxIntakeResult {
    NotificationOutboxIntakeResult {
        outbox_event_id: receipt.outbox_event_id,
        source_inbox_id: receipt.source_inbox_id,
        source_slug: receipt.source_slug,
        event_type: receipt.event_type,
        source_revision: receipt.source_revision,
        replayed,
    }
}

fn rejection_result(
    rejection: intake_rejection::Model,
    replayed: bool,
) -> NotificationOutboxIntakeRejection {
    NotificationOutboxIntakeRejection {
        outbox_event_id: rejection.outbox_event_id,
        event_type: rejection.event_type,
        schema_version: rejection.schema_version,
        error_code: rejection.error_code,
        replayed,
    }
}

fn now() -> DateTime<FixedOffset> {
    Utc::now().fixed_offset()
}
