use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustok_core::events::{EventTransport, ReliabilityLevel};
use rustok_distribution::notification_intake::{
    CanonicalNotificationIntakeDecoder, notification_intake_decoder,
};
use rustok_events::{ContractEventEnvelope, EventEnvelope};
use rustok_events_module::OutboxIntakeSource;
use rustok_notifications::{
    DEFAULT_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE, NotificationError, NotificationEventIntake,
    NotificationOutboxEnvelopeDecoder, NotificationOutboxIntakeOutcome,
    NotificationOutboxIntakeReceiptPort, NotificationOutboxIntakeWorker, NotificationResult,
};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::services::app_lifecycle::DirectWorkerRegistrationLock;
use crate::services::server_runtime_context::published_worker_running;
use crate::services::server_runtime_context::{
    ServerRuntimeContext, ServerRuntimeStartReservation,
};
use crate::services::stop_handle::{StopHandle, may_admit_next_worker_operation};

pub const NOTIFICATION_OUTBOX_INTAKE_ENABLED_ENV: &str =
    "RUSTOK_NOTIFICATIONS_OUTBOX_INTAKE_ENABLED";
const OUTBOX_INTAKE_POLL_INTERVAL: Duration = Duration::from_millis(500);
const NOTIFICATION_OUTBOX_CONSUMER_KEY: &str = "notifications.outbox-intake";
static NOTIFICATION_OUTBOX_INTAKE_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

/// Adds durable Notifications intake to the acknowledged Iggy delivery chain.
/// The consumer commits its broker offset after this transport and subsequent
/// effects complete. Deployments drain the Outbox intake before selecting this path.
pub fn with_notification_event_intake(
    db: sea_orm::DatabaseConnection,
    downstream: Arc<dyn EventTransport>,
) -> Arc<dyn EventTransport> {
    Arc::new(NotificationIntakeTransport {
        intake: NotificationEventIntake::new(db),
        decoder: notification_intake_decoder(),
        downstream,
    })
}

struct NotificationIntakeTransport {
    intake: NotificationEventIntake,
    decoder: Arc<dyn CanonicalNotificationIntakeDecoder>,
    downstream: Arc<dyn EventTransport>,
}

#[async_trait::async_trait]
impl EventTransport for NotificationIntakeTransport {
    async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
        if self.decoder.accepts_event_type(&envelope.event_type) {
            let canonical = ContractEventEnvelope::from_root_envelope(envelope.clone())
                .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
            self.accept(&canonical).await?;
        }
        self.downstream.publish(envelope).await
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> rustok_core::Result<()> {
        if self.decoder.accepts_event_type(envelope.event_type()) {
            self.accept(&envelope).await?;
        }
        self.downstream.publish_contract(envelope).await
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        self.downstream.reliability_level()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl NotificationIntakeTransport {
    async fn accept(&self, envelope: &ContractEventEnvelope) -> rustok_core::Result<()> {
        let event_id = envelope.id();
        let event_type = envelope.event_type();
        let schema_version = i16::try_from(envelope.schema_version()).map_err(|_| {
            rustok_core::Error::Validation("notification schema version exceeds SMALLINT".into())
        })?;
        let outcome = self
            .intake
            .process_source_event(
                event_id,
                event_type,
                schema_version,
                self.decoder.decode_contract(envelope),
            )
            .await
            .map_err(|error| {
                tracing::error!(
                    %event_id,
                    %event_type,
                    error_code = error.stable_code(),
                    "Notification event intake failed"
                );
                rustok_core::Error::External(error.stable_code().to_owned())
            })?;
        if let NotificationOutboxIntakeOutcome::Rejected(rejection) = outcome {
            tracing::warn!(
                %event_id,
                %event_type,
                error_code = %rejection.error_code,
                "Notification event was quarantined"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct ServerNotificationOutboxIntakeReceiptPort;

#[async_trait::async_trait]
impl NotificationOutboxIntakeReceiptPort for ServerNotificationOutboxIntakeReceiptPort {
    async fn acknowledge_in_transaction(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        consumer_key: &str,
        outbox_event_id: Uuid,
        event_type: &str,
    ) -> NotificationResult<()> {
        OutboxIntakeSource::acknowledge_in_transaction(
            transaction,
            consumer_key,
            outbox_event_id,
            event_type,
        )
        .await
        .map_err(NotificationError::Database)
    }
}

// The registration and durable receipt backfill are one startup lifecycle.
// A concurrent bootstrap must not run another backfill before this one ends.
struct NotificationOutboxIntakeStartupReservation;

pub struct NotificationOutboxIntakeWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl NotificationOutboxIntakeWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    /// Await a durable worker's current operation after the shutdown signal.
    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

pub async fn start_notification_outbox_intake_if_enabled(ctx: &ServerRuntimeContext) -> Result<()> {
    if !ctx.settings().runtime.runs_background_workers()
        || crate::services::event_delivery_settings_service::EventDeliverySettingsService::active_profile(ctx)
            == crate::common::settings::EventDeliveryProfile::Iggy
    {
        return Ok(());
    }
    if published_worker_running::<NotificationOutboxIntakeWorkerHandle>(
        ctx,
        "Notification outbox intake worker",
        NotificationOutboxIntakeWorkerHandle::is_finished,
    )? {
        return Ok(());
    }
    if !outbox_intake_enabled_from_environment() {
        tracing::info!(
            variable = NOTIFICATION_OUTBOX_INTAKE_ENABLED_ENV,
            "Notification outbox intake disabled by explicit runtime flag"
        );
        return Ok(());
    }

    ctx.require_worker_owner("notifications", "Notification outbox intake worker")?;
    ctx.require_runtime_worker::<NotificationOutboxIntakeWorkerHandle>();
    let stop = StopHandle::ensure(ctx);
    ensure_intake_bootstrap_not_stopping(&stop)?;
    let Some(reservation) =
        ServerRuntimeStartReservation::try_claim(ctx, NotificationOutboxIntakeStartupReservation)
    else {
        // Another caller is still preparing this worker; a successful return
        // would falsely tell bootstrap it is running if that starter fails.
        if published_worker_running::<NotificationOutboxIntakeWorkerHandle>(
            ctx,
            "Notification outbox intake worker",
            NotificationOutboxIntakeWorkerHandle::is_finished,
        )? {
            return Ok(());
        }
        return Err(Error::Message(
            "Notification outbox intake worker startup is already in progress; retry".to_string(),
        ));
    };
    if published_worker_running::<NotificationOutboxIntakeWorkerHandle>(
        ctx,
        "Notification outbox intake worker",
        NotificationOutboxIntakeWorkerHandle::is_finished,
    )? {
        return Ok(());
    }

    let decoder: Arc<dyn NotificationOutboxEnvelopeDecoder> = notification_intake_decoder();
    let accepted_event_types = decoder.accepted_event_types();
    let source = Arc::new(OutboxIntakeSource::new(ctx.db_clone()));
    source
        .register_complete_required_event_types(
            NOTIFICATION_OUTBOX_CONSUMER_KEY,
            &accepted_event_types,
        )
        .await
        .map_err(|error| {
            Error::Message(format!(
                "notification outbox consumer registration failed: {error}"
            ))
        })?;

    ensure_intake_bootstrap_not_stopping(&stop)?;
    let worker = NotificationOutboxIntakeWorker::new(
        ctx.db_clone(),
        source.clone(),
        decoder,
        DEFAULT_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE,
    )
    .map_err(|error| Error::Message(format!("notification outbox intake is invalid: {error}")))?
    .with_receipt_port(
        NOTIFICATION_OUTBOX_CONSUMER_KEY,
        Arc::new(ServerNotificationOutboxIntakeReceiptPort),
    )
    .map_err(|error| {
        Error::Message(format!(
            "notification outbox receipt port is invalid: {error}"
        ))
    })?;

    // Reconcile terminal receipts created before the generic Outbox consumer
    // ledger existed. Registration/backfill run before runtime workers (and
    // therefore retention) are started by server_bootstrap.
    let mut cursor = None;
    loop {
        ensure_intake_bootstrap_not_stopping(&stop)?;
        let ids = worker
            .terminal_outbox_event_ids_after(cursor, DEFAULT_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE)
            .await
            .map_err(|error| {
                Error::Message(format!(
                    "notification outbox receipt backfill failed: {error}"
                ))
            })?;
        ensure_intake_bootstrap_not_stopping(&stop)?;
        if ids.is_empty() {
            break;
        }
        for outbox_event_id in &ids {
            ensure_intake_bootstrap_not_stopping(&stop)?;
            source
                .acknowledge_existing(NOTIFICATION_OUTBOX_CONSUMER_KEY, *outbox_event_id)
                .await
                .map_err(|error| {
                    Error::Message(format!(
                        "notification outbox receipt backfill failed for {outbox_event_id}: {error}"
                    ))
                })?;
        }
        cursor = ids.last().copied();
        if ids.len() < DEFAULT_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE {
            break;
        }
    }

    // No blocking mutex is held during the async registration/backfill.
    // Serialize only the final stop check and handle publication with the
    // shutdown take, after all database preparation has completed.
    let registration = DirectWorkerRegistrationLock::ensure(ctx);
    let _registration_guard = registration
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ensure_intake_bootstrap_not_stopping(&stop)?;
    let stop_rx = stop.subscribe();
    let instance_id = NOTIFICATION_OUTBOX_INTAKE_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);

    tracing::info!(
        instance_id,
        batch_size = worker.batch_size(),
        "Starting notification outbox intake worker"
    );
    ctx.shared_insert(NotificationOutboxIntakeWorkerHandle {
        instance_id,
        _handle: tokio::spawn(notification_outbox_intake_loop(worker, stop_rx)),
    });
    reservation.commit();
    Ok(())
}

/// An interrupted initial receipt backfill is safe to resume: every receipt is
/// idempotent, and the cursor is transient rather than persisted. Stop before
/// claiming the next receipt when host shutdown has already started.
fn ensure_intake_bootstrap_not_stopping(stop: &StopHandle) -> Result<()> {
    if stop.is_stopping() {
        return Err(Error::Message(
            "notification outbox intake bootstrap interrupted by server shutdown".to_string(),
        ));
    }
    Ok(())
}

async fn notification_outbox_intake_loop(
    worker: NotificationOutboxIntakeWorker,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    // This cursor is only a fairness hint, never a durable receipt.
    // Failed envelopes remain pending and are revisited after wrap/restart.
    let mut cursor = None;
    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!("Notification outbox intake stopped");
            return;
        }

        let event_ids = match worker.pending_outbox_page_after(cursor.as_ref()).await {
            Ok(page) => {
                cursor = page.next_cursor;
                page.event_ids
            }
            Err(error) => {
                tracing::error!(
                    error_code = error.stable_code(),
                    retryable = error.is_retryable(),
                    "Notification outbox intake failed to select committed envelopes"
                );
                // Keep the current position on selection failure.
                Vec::new()
            }
        };

        for outbox_event_id in event_ids {
            if !may_admit_next_worker_operation(&stop_rx) {
                tracing::info!("Notification outbox intake stopped before next envelope");
                return;
            }

            match worker.process_outbox_event(outbox_event_id).await {
                Ok(NotificationOutboxIntakeOutcome::Accepted(result)) => tracing::debug!(
                    outbox_event_id = %result.outbox_event_id,
                    source_inbox_id = %result.source_inbox_id,
                    source_slug = result.source_slug,
                    event_type = result.event_type,
                    source_revision = result.source_revision,
                    replayed = result.replayed,
                    "Notification source envelope accepted from outbox"
                ),
                Ok(NotificationOutboxIntakeOutcome::Rejected(result)) => tracing::error!(
                    outbox_event_id = %result.outbox_event_id,
                    event_type = result.event_type,
                    schema_version = result.schema_version,
                    error_code = result.error_code,
                    replayed = result.replayed,
                    "Notification source envelope moved to permanent intake quarantine"
                ),
                Err(error) => tracing::warn!(
                    outbox_event_id = %outbox_event_id,
                    error_code = error.stable_code(),
                    retryable = error.is_retryable(),
                    "Notification outbox intake has no terminal record; envelope will be retried"
                ),
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(OUTBOX_INTAKE_POLL_INTERVAL) => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    tracing::info!("Notification outbox intake received shutdown signal");
                    return;
                }
            }
        }
    }
}

pub(crate) fn outbox_intake_enabled_from_environment() -> bool {
    match std::env::var(NOTIFICATION_OUTBOX_INTAKE_ENABLED_ENV) {
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "" | "0" | "false" | "no" | "off" => false,
            _ => {
                tracing::warn!(
                    variable = NOTIFICATION_OUTBOX_INTAKE_ENABLED_ENV,
                    value,
                    "Invalid notification outbox intake flag; keeping intake disabled"
                );
                false
            }
        },
        Err(std::env::VarError::NotPresent) => false,
        Err(_error) => {
            tracing::warn!(
                variable = NOTIFICATION_OUTBOX_INTAKE_ENABLED_ENV,
                failure_code = "notification_outbox_intake_flag_unreadable",
                "Notification outbox intake flag is unreadable; keeping intake disabled"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn intake_backfill_checks_host_shutdown_before_starting_more_work() {
        let (stop, _receiver) = super::StopHandle::new();
        assert!(super::ensure_intake_bootstrap_not_stopping(&stop).is_ok());
        stop.stop().await;
        assert!(super::ensure_intake_bootstrap_not_stopping(&stop).is_err());
        let late_subscriber = stop.subscribe();
        assert!(*late_subscriber.borrow());
    }

    use rustok_events::{ContractEventEnvelope, DomainEvent, EventEnvelope};
    use rustok_notifications::NotificationError;
    use rustok_notifications::api::{
        NotificationSourceEventRef, NotificationSourceSlug, NotificationTypeKey,
    };
    use uuid::Uuid;

    #[tokio::test]
    async fn delivered_messenger_messages_reuse_historical_intake_without_outbox() {
        use rustok_core::{MigrationSource, events::MemoryTransport};
        use rustok_notifications::{NotificationOutboxIntakeOutcome, NotificationsModule};
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        use sea_orm_migration::SchemaManager;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id TEXT PRIMARY KEY);
             CREATE TABLE users (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL);",
        )
        .await
        .unwrap();
        let schema = SchemaManager::new(&db);
        for migration in NotificationsModule.migrations() {
            migration.up(&schema).await.unwrap();
        }
        assert!(!schema.has_table("sys_events").await.unwrap());

        let tenant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id) VALUES (?)",
            [tenant_id.into()],
        ))
        .await
        .unwrap();
        let conversation_id = Uuid::new_v4();
        let sender_id = Uuid::new_v4();
        let message = |message_id| {
            ContractEventEnvelope::from_root_envelope(EventEnvelope::new(
                tenant_id,
                Some(sender_id),
                DomainEvent::MessengerMessageDispatched {
                    conversation_id,
                    sender_id,
                    message_id,
                },
            ))
            .unwrap()
        };
        let first = message(41);
        let second = message(42);
        let historical = || {
            NotificationSourceEventRef::new(
                tenant_id,
                conversation_id,
                NotificationSourceSlug::new("messenger").unwrap(),
                NotificationTypeKey::new("messenger.message.dispatched").unwrap(),
                41,
            )
            .map_err(|_| NotificationError::InvalidEvent)
        };
        let intake = super::NotificationEventIntake::new(db.clone());
        let initial = intake
            .process_event(first.id(), first.event_type(), 1, historical())
            .await
            .unwrap();

        let downstream = std::sync::Arc::new(MemoryTransport::new());
        let _subscription = downstream.subscribe();
        let adapter = super::with_notification_event_intake(db.clone(), downstream);
        adapter.publish_contract(first.clone()).await.unwrap();
        adapter.publish_contract(second.clone()).await.unwrap();
        adapter.publish_contract(second.clone()).await.unwrap();
        let accepted = |outcome| match outcome {
            NotificationOutboxIntakeOutcome::Accepted(receipt) => receipt,
            other => panic!("expected intake acceptance, got {other:?}"),
        };
        let initial = accepted(initial);
        let first = accepted(
            intake
                .process_event(first.id(), first.event_type(), 1, historical())
                .await
                .unwrap(),
        );
        let second = accepted(
            intake
                .process_source_event(
                    second.id(),
                    second.event_type(),
                    1,
                    super::notification_intake_decoder().decode_contract(&second),
                )
                .await
                .unwrap(),
        );
        assert!(first.replayed && second.replayed);
        assert_eq!(first.source_inbox_id, initial.source_inbox_id);
        assert_ne!(second.source_inbox_id, initial.source_inbox_id);

        // Neither transport entrypoint may quarantine an event it does not
        // claim. Both must leave it available for other durable consumers.
        let foreign = EventEnvelope::new(tenant_id, None, DomainEvent::TenantCreated { tenant_id });
        adapter.publish(foreign.clone()).await.unwrap();
        adapter
            .publish_contract(ContractEventEnvelope::from_root_envelope(foreign).unwrap())
            .await
            .unwrap();
        let counts = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT (SELECT COUNT(*) FROM notification_outbox_intake_receipts) AS accepted,
                        (SELECT COUNT(*) FROM notification_outbox_intake_rejections) AS rejected",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(counts.try_get::<i64>("", "accepted").unwrap(), 2);
        assert_eq!(counts.try_get::<i64>("", "rejected").unwrap(), 0);
    }
}
