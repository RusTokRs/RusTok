//! Broker-neutral delivery handling for isolated module builds.

pub mod host;

use async_trait::async_trait;
use rustok_events::{DomainEvent, EventEnvelope, ValidateEvent};
use rustok_events_module::{
    ContractConsumer, ContractDelivery, ContractEventDelivery, IggyConsumerRuntime,
};
use rustok_iggy::{IggyTransport, MODULE_BUILD_TOPIC};
use rustok_modules::{
    ModuleBuildProtocolError, ModuleBuildResultRecord, ModuleBuildWorker, SeaOrmModuleBuildService,
};
use sea_orm::DatabaseConnection;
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
    pub project_id: String,
    pub attempt: u32,
}

/// External broker adapter. An implementation must acknowledge a delivery only
/// after [`ModuleBuildDeliveryConsumer::process`] succeeds. It deliberately
/// has no direct database or build-tool API.
#[async_trait]
pub trait ModuleBuildDeliverySource: Send + Sync {
    async fn acknowledge(&self, delivery_id: Uuid) -> Result<(), String>;
}

/// Events-backed adapter for the dedicated module-build subscription.
/// Iggy is the currently implemented broker backend for this independent host.
/// Events owns cursor admission, publication verification, ACK and shutdown;
/// this adapter owns only the normalized owner delivery and outstanding ID.
pub struct IggyModuleBuildDeliverySource {
    consumer: ContractConsumer,
    pending: Mutex<Option<(Uuid, ContractEventDelivery)>>,
}

impl std::fmt::Debug for IggyModuleBuildDeliverySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IggyModuleBuildDeliverySource")
            .field("consumer_group", &MODULE_BUILD_CONSUMER_GROUP)
            .finish()
    }
}

impl IggyModuleBuildDeliverySource {
    /// Resolve the independent subscription through the Events deployment
    /// authority. No unscoped broker constructor or transport fallback.
    pub async fn open_for_database(
        db: DatabaseConnection,
        transport: Arc<IggyTransport>,
    ) -> Result<Self, String> {
        let runtime = IggyConsumerRuntime::for_database(db, transport)
            .await
            .map_err(|error| error.to_string())?;
        let (_stop, stopped) = tokio::sync::watch::channel(false);
        let consumer = runtime
            .open_contract_consumer(MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC, &stopped)
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "Events refused the module-build subscription".to_owned())?;
        Ok(Self {
            consumer,
            pending: Mutex::new(None),
        })
    }

    /// Releases the broker group without acknowledging an outstanding build.
    pub async fn shutdown(&self) -> Result<(), String> {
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
        let Some(consumed) = self
            .consumer
            .receive_delivery()
            .await
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let consumed = match consumed {
            ContractDelivery::Event(delivery) => delivery,
            ContractDelivery::DecodeFailure(failure) => {
                return Err(format!(
                    "Events refused module-build decoding: {}",
                    failure.stable_error_code(),
                ));
            }
        };
        let envelope = consumed
            .envelope()
            .clone()
            .into_root_envelope()
            .map_err(|error| error.to_string())?;
        let delivery = parse_build_delivery(&envelope)?;
        self.consumer
            .verify_published_delivery(&consumed)
            .await
            .map_err(|error| error.to_string())?;
        *pending = Some((delivery.delivery_id, consumed));
        Ok(Some(delivery))
    }
}

fn parse_build_delivery(envelope: &EventEnvelope) -> Result<ModuleBuildDelivery, String> {
    validate_delivery_envelope(envelope)?;

    let DomainEvent::ModuleBuildQueued {
        request_id,
        tenant_id,
        project_id,
        attempt,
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
        project_id: project_id.clone(),
        attempt: *attempt,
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
        // Any ACK failure is terminal for this cursor, including uncertain
        // broker outcomes or a confirmed ACK with SQL cleanup failure. Do not
        // allow a subsequent receive on this outstanding delivery.
        self.consumer
            .acknowledge_published_delivery(consumed)
            .await
            .map_err(|error| error.to_string())?;
        *pending = None;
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
            .dispatch_queued(
                delivery.tenant_id,
                delivery.request_id,
                &delivery.project_id,
                delivery.attempt,
                self.worker,
            )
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
/// An unresolved claim must remain an error so the broker redelivery can
/// read an exact terminal receipt without executing again.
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

    use super::{
        ModuleBuildDeliveryResult, map_delivery_error, parse_build_delivery,
        validate_delivery_envelope,
    };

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
        let envelope = queued_envelope();
        assert!(validate_delivery_envelope(&envelope).is_ok());
        let delivery = parse_build_delivery(&envelope).expect("exact queue facts");
        assert_eq!(delivery.tenant_id, envelope.tenant_id);
        assert_eq!(delivery.project_id, "module-build-test");
        assert_eq!(delivery.attempt, 1);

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
            map_delivery_error(ModuleBuildProtocolError::ReconciliationRequired),
            Err(ModuleBuildProtocolError::ReconciliationRequired)
        );
        assert_eq!(
            map_delivery_error(ModuleBuildProtocolError::NotQueued),
            Ok(ModuleBuildDeliveryResult::AlreadySettled)
        );
    }
}
