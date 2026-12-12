//! Broker-neutral delivery handling for isolated module builds.

pub mod host;

use async_trait::async_trait;
use rustok_events::{ContractEventEnvelope, DomainEvent, EventEnvelope, ValidateEvent};
use rustok_iggy::postgres_journal::{PostgresEventJournal, PostgresJournalTransport};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait};
use rustok_iggy::{ConsumedEvent, IggyTransport, MODULE_BUILD_TOPIC, PersistentConsumerGroup};
use rustok_modules::{
    ModuleBuildProtocolError, ModuleBuildResultRecord, ModuleBuildWorker, SeaOrmModuleBuildService,
};
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

pub use host::{ModuleBuildDispatcherConfig, run_dispatcher};

pub use rustok_modules::MODULE_BUILD_CONSUMER_GROUP;

/// Broker message already filtered to `module.build.queued`. The broker adapter
/// owns decoding and offset/ack-token handling; the owner delivery component
/// receives only the immutable correlation facts it needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleBuildDelivery {
    pub delivery_id: Uuid,
    pub request_id: Uuid,
    pub tenant_id: Uuid,
}

/// External broker adapter. An implementation must acknowledge a delivery only
/// after [`ModuleBuildDeliveryConsumer::process`] succeeds. It deliberately
/// has no direct database or build-tool API.
#[async_trait]
pub trait ModuleBuildDeliverySource: Send + Sync {
    async fn acknowledge(&self, delivery_id: Uuid) -> Result<(), String>;
}

/// Iggy adapter for the dedicated `module-build` topic.
///
/// This adapter retains one persistent remote cursor. It exposes a delivery
/// only after validating its event payload, and commits its offset exclusively
/// after the owner service persisted a result or recognized an idempotent
/// redelivery. Keeping the transport alive in the adapter also keeps the
/// connector session alive for the cursor's full lifetime.
pub struct IggyModuleBuildDeliverySource {
    _transport: Arc<IggyTransport>,
    consumer: PersistentConsumerGroup,
    pending: Mutex<Option<(Uuid, ConsumedEvent)>>,
    journal: Option<JournalDeliveryScope>,
}

struct JournalDeliveryScope {
    db: DatabaseConnection,
    route: String,
    generation: i64,
}

impl JournalDeliveryScope {
    async fn verify_generation(&self) -> Result<(), String> {
        let generation = PostgresJournalTransport::consumer_generation(&self.db, &self.route)
            .await.map_err(|error| error.to_string())?;
        if generation != self.generation {
            return Err("Iggy dispatcher cursor generation changed".to_owned());
        }
        Ok(())
    }

    // The caller decides when the admitted operation ends. In particular,
    // the transaction must survive the actual broker acknowledgement.
    async fn fence_publication(&self, envelope: &EventEnvelope) -> Result<DatabaseTransaction, String> {
        let envelope = ContractEventEnvelope::from_root_envelope(envelope.clone())
            .map_err(|error| error.to_string())?;
        let txn = self.db.begin().await.map_err(|error| error.to_string())?;
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await.map_err(|error| error.to_string())?;
        match PostgresJournalTransport::verify_consumer_publication_on(
            &txn, &self.route, self.generation, &envelope,
        ).await {
            Ok(()) => Ok(txn),
            Err(error) => {
                txn.rollback().await.map_err(|rollback| format!("{error}; journal fence rollback failed: {rollback}"))?;
                Err(error.to_string())
            }
        }
    }
}

impl std::fmt::Debug for IggyModuleBuildDeliverySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IggyModuleBuildDeliverySource")
            .field("consumer_group", &MODULE_BUILD_CONSUMER_GROUP)
            .finish()
    }
}

impl IggyModuleBuildDeliverySource {
    /// Opens the module-build consumer group on an already initialized remote
    /// Iggy transport. The configured broker topology must provision the
    /// `module-build` topic before the dispatcher starts.
    pub async fn open(transport: Arc<IggyTransport>) -> Result<Self, String> {
        Self::open_with_scope(transport, None).await
    }

    /// Production entry point. A standalone journal is authoritative even
    /// when this independent process has its own broker configuration.
    /// Historical Outbox-backed delivery retains its existing adapter.
    pub async fn open_for_database(
        db: DatabaseConnection,
        transport: Arc<IggyTransport>,
    ) -> Result<Self, String> {
        let journal = if PostgresEventJournal::from_bound_checkpoint(&db)
            .await.map_err(|error| error.to_string())?.is_some()
        {
            let route = transport.admitted_route_fingerprint().to_owned();
            let generation = PostgresJournalTransport::verify_consumer_group_route(
                &db, &transport, MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC,
            ).await.map_err(|error| error.to_string())?;
            Some(JournalDeliveryScope { db, route, generation })
        } else {
            None
        };
        Self::open_with_scope(transport, journal).await
    }

    async fn open_with_scope(
        transport: Arc<IggyTransport>,
        journal: Option<JournalDeliveryScope>,
    ) -> Result<Self, String> {
        let consumer = transport
            .open_persistent_consumer_group(MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(scope) = &journal {
            let checked = PostgresJournalTransport::verify_consumer_group_route(
                &scope.db, &transport, MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC,
            ).await.map_err(|error| error.to_string()).and_then(|actual| {
                if actual == scope.generation { Ok(()) } else {
                    Err("Iggy dispatcher generation changed while joining".to_owned())
                }
            });
            if let Err(error) = checked {
                if let Err(cleanup) = consumer.shutdown().await {
                    return Err(format!("{error}; failed to close refused dispatcher cursor: {cleanup}"));
                }
                return Err(error);
            }
        }
        Ok(Self {
            _transport: transport,
            consumer,
            pending: Mutex::new(None),
            journal,
        })
    }

    /// Releases the broker group without acknowledging an outstanding build.
    pub(crate) async fn shutdown(&self) -> Result<(), String> {
        self.consumer
            .shutdown()
            .await
            .map_err(|error| error.to_string())
    }

    /// Receives one validated queue delivery without committing its Iggy
    /// offset. An outstanding delivery must be acknowledged before calling
    /// this method again.
    pub async fn receive(&self) -> Result<Option<ModuleBuildDelivery>, String> {
        let mut pending = self.pending.lock().await;
        if pending.is_some() {
            return Err(
                "acknowledge the outstanding module-build delivery before receiving another"
                    .to_string(),
            );
        }
        // Do not retain a SQL transaction across idle polling. Check
        // admission on both sides, including a poll with no delivery.
        if let Some(journal) = &self.journal {
            journal.verify_generation().await?;
        }
        let consumed = self.consumer.receive().await.map_err(|error| error.to_string())?;
        if let Some(journal) = &self.journal {
            journal.verify_generation().await?;
        }
        let Some(consumed) = consumed else {
            return Ok(None);
        };
        let delivery = parse_build_delivery(&consumed.envelope)?;
        if let Some(journal) = &self.journal {
            journal.fence_publication(&consumed.envelope).await?
                .commit().await.map_err(|error| error.to_string())?;
        }
        *pending = Some((delivery.delivery_id, consumed));
        Ok(Some(delivery))
    }
}

fn parse_build_delivery(envelope: &EventEnvelope) -> Result<ModuleBuildDelivery, String> {
    validate_delivery_envelope(envelope)?;

    let DomainEvent::ModuleBuildQueued {
        request_id,
        tenant_id,
        ..
    } = &envelope.event
    else {
        return Err(format!(
            "module-build topic contained unexpected event type {}",
            envelope.event_type
        ));
    };
    if *tenant_id != envelope.tenant_id {
        return Err(format!(
            "module-build event {} has mismatched envelope and payload tenant IDs",
            envelope.id
        ));
    }

    Ok(ModuleBuildDelivery {
        delivery_id: envelope.id,
        request_id: *request_id,
        tenant_id: *tenant_id,
    })
}

fn validate_delivery_envelope(envelope: &EventEnvelope) -> Result<(), String> {
    if envelope.id.is_nil()
        || envelope.correlation_id.is_nil()
        || envelope.tenant_id.is_nil()
        || envelope.actor_id.is_some_and(|actor_id| actor_id.is_nil())
        || envelope
            .causation_id
            .is_some_and(|causation_id| causation_id.is_nil())
    {
        return Err("module-build delivery envelope contains a nil identity".to_string());
    }
    if envelope.event_type != envelope.event.event_type()
        || envelope.schema_version != envelope.event.schema_version()
    {
        return Err("module-build delivery envelope metadata does not match its event".to_string());
    }
    envelope
        .event
        .validate()
        .map_err(|error| format!("module-build delivery event is invalid: {error}"))
}

#[async_trait]
impl ModuleBuildDeliverySource for IggyModuleBuildDeliverySource {
    async fn acknowledge(&self, delivery_id: Uuid) -> Result<(), String> {
        let mut pending = self.pending.lock().await;
        let (pending_id, consumed) = pending.as_ref().ok_or_else(|| {
            "module-build delivery acknowledgement has no outstanding broker message".to_string()
        })?;
        if *pending_id != delivery_id {
            return Err("module-build delivery acknowledgement does not match the outstanding broker message"
                .to_string());
        }
        let fence = match &self.journal {
            Some(journal) => Some(journal.fence_publication(&consumed.envelope).await?),
            None => None,
        };
        let acknowledged = self.consumer.acknowledge(consumed).await;
        match acknowledged {
            Ok(()) => {
                // The broker committed the offset. Do not retain a stale
                // pending token even if releasing the SQL fence fails.
                *pending = None;
                if let Some(txn) = fence {
                    txn.commit().await.map_err(|error| format!(
                        "Module-build broker ACK succeeded; journal fence commit failed: {error}"
                    ))?;
                }
            }
            Err(error) => {
                if let Some(txn) = fence {
                    txn.rollback().await.map_err(|rollback| format!(
                        "{error}; journal fence rollback failed: {rollback}"
                    ))?;
                }
                return Err(error.to_string());
            }
        }
        Ok(())
    }
}

/// Result of one delivery attempt. A terminal result may already have been
/// persisted when a broker redelivers an older queue notification. A live
/// claim is not terminal settlement and must leave the delivery unacknowledged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleBuildDeliveryResult {
    Persisted(ModuleBuildResultRecord),
    AlreadySettled,
}

/// Coordinates an external broker delivery with the owner-side queue/result
/// contract. It cannot execute Cargo and does not expose the worker process.
pub struct ModuleBuildDeliveryConsumer<'a, W: ?Sized> {
    service: &'a SeaOrmModuleBuildService,
    worker: &'a W,
}

impl<'a, W: ?Sized> std::fmt::Debug for ModuleBuildDeliveryConsumer<'a, W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleBuildDeliveryConsumer")
            .finish_non_exhaustive()
    }
}

impl<'a, W> ModuleBuildDeliveryConsumer<'a, W>
where
    W: ModuleBuildWorker + ?Sized,
{
    pub fn new(service: &'a SeaOrmModuleBuildService, worker: &'a W) -> Self {
        Self { service, worker }
    }

    /// Performs owner-validated remote delivery. Callers acknowledge the
    /// broker delivery only after this returns `Ok`.
    pub async fn process(
        &self,
        delivery: &ModuleBuildDelivery,
    ) -> Result<ModuleBuildDeliveryResult, ModuleBuildProtocolError> {
        match self
            .service
            .dispatch_queued(delivery.tenant_id, delivery.request_id, self.worker)
            .await
        {
            Ok(record) => Ok(ModuleBuildDeliveryResult::Persisted(record)),
            Err(error) => {
                let outcome = map_delivery_error(error)?;
                self.service
                    .load_completed(delivery.tenant_id, delivery.request_id)
                    .await?;
                Ok(outcome)
            }
        }
    }

    /// Executes and acknowledges one broker delivery. A source failure is
    /// surfaced after result persistence so the broker can redeliver safely.
    pub async fn process_and_acknowledge<S>(
        &self,
        source: &S,
        delivery: ModuleBuildDelivery,
    ) -> Result<ModuleBuildDeliveryResult, ModuleBuildProtocolError>
    where
        S: ModuleBuildDeliverySource + ?Sized,
    {
        let result = self.process(&delivery).await?;
        source
            .acknowledge(delivery.delivery_id)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        Ok(result)
    }
}

/// Only a terminal-state indication is eligible for replay verification.
/// A live claim must remain an error so the broker can redeliver after
/// completion or lease expiry.
fn map_delivery_error(
    error: ModuleBuildProtocolError,
) -> Result<ModuleBuildDeliveryResult, ModuleBuildProtocolError> {
    match error {
        ModuleBuildProtocolError::NotQueued => Ok(ModuleBuildDeliveryResult::AlreadySettled),
        error => Err(error),
    }
}

#[cfg(test)]
mod contract_tests;

#[cfg(test)]
mod tests {
    use rustok_events::{DomainEvent, EventEnvelope};
    use rustok_modules::ModuleBuildProtocolError;
    use uuid::Uuid;

    use super::{ModuleBuildDeliveryResult, map_delivery_error, validate_delivery_envelope};

    fn queued_envelope() -> EventEnvelope {
        let tenant_id = Uuid::new_v4();
        EventEnvelope::new(
            tenant_id,
            Some(Uuid::new_v4()),
            DomainEvent::ModuleBuildQueued {
                request_id: Uuid::new_v4(),
                tenant_id,
                project_id: "module-build-test".to_string(),
                attempt: 1,
            },
        )
    }

    #[test]
    fn build_delivery_envelope_requires_valid_matching_metadata() {
        assert!(validate_delivery_envelope(&queued_envelope()).is_ok());

        let mut nil_tenant = queued_envelope();
        nil_tenant.tenant_id = Uuid::nil();
        assert!(validate_delivery_envelope(&nil_tenant).is_err());

        let mut wrong_type = queued_envelope();
        wrong_type.event_type = "module.build.completed".to_string();
        assert!(validate_delivery_envelope(&wrong_type).is_err());

        let mut invalid_payload = queued_envelope();
        invalid_payload.event = DomainEvent::ModuleBuildQueued {
            request_id: Uuid::nil(),
            tenant_id: invalid_payload.tenant_id,
            project_id: "module-build-test".to_string(),
            attempt: 1,
        };
        assert!(validate_delivery_envelope(&invalid_payload).is_err());
    }

    #[test]
    fn live_execution_claim_remains_unacknowledged() {
        assert_eq!(
            map_delivery_error(ModuleBuildProtocolError::ExecutionInProgress),
            Err(ModuleBuildProtocolError::ExecutionInProgress)
        );
        assert_eq!(
            map_delivery_error(ModuleBuildProtocolError::NotQueued),
            Ok(ModuleBuildDeliveryResult::AlreadySettled)
        );
    }
}
