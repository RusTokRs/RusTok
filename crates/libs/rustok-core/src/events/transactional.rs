use super::{
    ContractEventWriteOnceError, EventTransport, ReliabilityLevel, TransactionalEventWriter,
};
use crate::{Error, Result};
use rustok_events::{
    ContractEventEnvelope, DomainEvent, EventContract, EventEnvelope, ValidateEvent,
};
use sea_orm::DatabaseTransaction;
use std::sync::Arc;
use uuid::Uuid;

/// Validates and publishes events through the transport selected by the host.
#[derive(Clone)]
pub struct TransactionalEventBus {
    transport: Option<Arc<dyn EventTransport>>,
    #[cfg(feature = "test-transport-fallback")]
    allow_test_transport_fallback: bool,
}

#[async_trait::async_trait]
impl TransactionalEventWriter for TransactionalEventBus {
    async fn write_event(
        &self,
        transaction: &DatabaseTransaction,
        envelope: EventEnvelope,
    ) -> Result<()> {
        let transport = self.transport()?;
        if !transport.supports_transactional_writes() {
            return Err(transactional_transport_required(transport));
        }
        envelope
            .validate_registered_schema()
            .map_err(|error| Error::Validation(error.to_string()))?;
        transport
            .write_root_in_transaction(transaction, envelope)
            .await
    }
}

impl TransactionalEventBus {
    /// Constructs a host-selected bus. The historical test feature enables
    /// non-durable publication for this constructor; strict callers use
    /// `new_strict` even if another dependency enables that feature.
    pub fn new(transport: Arc<dyn EventTransport>) -> Self {
        #[cfg(feature = "test-transport-fallback")]
        {
            Self::new_with_test_fallback(transport)
        }
        #[cfg(not(feature = "test-transport-fallback"))]
        {
            Self::new_strict(transport)
        }
    }

    /// Explicitly permits non-durable publication in a test graph.
    /// A fallback publication can survive rollback. This constructor
    /// is unavailable unless the test compatibility feature is enabled.
    #[cfg(feature = "test-transport-fallback")]
    pub fn new_with_test_fallback(transport: Arc<dyn EventTransport>) -> Self {
        Self {
            transport: Some(transport),
            allow_test_transport_fallback: true,
        }
    }

    /// Requires transactional transport writes even in a feature-unified
    /// test graph. Cloning preserves the restriction; it does not change
    /// the selected transport or restrict explicit non-transactional publish.
    pub fn new_strict(transport: Arc<dyn EventTransport>) -> Self {
        Self {
            transport: Some(transport),
            #[cfg(feature = "test-transport-fallback")]
            allow_test_transport_fallback: false,
        }
    }

    /// Allows a read facade to reuse an owner service without opening a delivery transport.
    /// An unexpected write fails even when the test transport fallback is enabled.
    pub fn read_only() -> Self {
        Self {
            transport: None,
            #[cfg(feature = "test-transport-fallback")]
            allow_test_transport_fallback: false,
        }
    }

    /// Identifies the selected delivery transport for capability-specific
    /// diagnostics. A read-only bus has not admitted a publisher.
    pub fn reliability_level(&self) -> Option<ReliabilityLevel> {
        self.transport
            .as_ref()
            .map(|transport| transport.reliability_level())
    }

    fn transport(&self) -> Result<&dyn EventTransport> {
        self.transport.as_deref().ok_or_else(|| {
            Error::Internal("event publishing requires a host-selected writer".into())
        })
    }

    pub async fn publish_bound_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: rustok_api::StorageScope,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> Result<()> {
        self.publish_in_tx(txn, scope.for_adapter(), actor_id, event)
            .await
    }

    pub async fn publish_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> Result<()> {
        self.publish_in_tx_with_envelope_id(txn, tenant_id, actor_id, event)
            .await
            .map(|_| ())
    }

    pub async fn publish_in_tx_with_envelope_id(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> Result<Uuid> {
        let envelope = Self::build_envelope(tenant_id, actor_id, event)?;
        let envelope_id = envelope.id;

        let transport = self.transport()?;
        if transport.supports_transactional_writes() {
            transport.write_root_in_transaction(txn, envelope).await?;
        } else {
            #[cfg(feature = "test-transport-fallback")]
            if self.allow_test_transport_fallback {
                transport.publish(envelope).await?;
                return Ok(envelope_id);
            }
            return Err(transactional_transport_required(transport));
        }

        Ok(envelope_id)
    }

    /// Appends a sealed event in the caller's transaction, or refuses the write.
    ///
    /// The host selects the transport; the owner retains commit and rollback.
    /// This operation never uses the non-transactional test fallback.
    pub async fn append_contract_in_tx<E: EventContract>(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: E,
    ) -> Result<()> {
        let transport = self.transport()?;
        if !transport.supports_transactional_writes() {
            return Err(transactional_transport_required(transport));
        }
        let envelope = Self::build_contract_envelope(tenant_id, actor_id, None, event)?;
        transport.write_contract_in_transaction(txn, envelope).await
    }

    /// Publishes a sealed typed event contract through the same owner transaction.
    ///
    /// Unlike the legacy root `DomainEvent` API, this supports module event families
    /// without reopening a platform-wide enum. External crates cannot implement
    /// `EventContract`, so arbitrary event names remain impossible.
    pub async fn publish_contract_in_tx<E>(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: E,
    ) -> Result<()>
    where
        E: EventContract,
    {
        self.publish_contract_in_tx_with_envelope_id(txn, tenant_id, actor_id, event)
            .await
            .map(|_| ())
    }

    pub async fn publish_contract_in_tx_with_envelope_id<E>(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: E,
    ) -> Result<Uuid>
    where
        E: EventContract,
    {
        let envelope = Self::build_contract_envelope(tenant_id, actor_id, None, event)?;
        self.write_contract_envelope_in_tx(txn, envelope).await
    }

    /// Writes a validated, already identified contract through the Events
    /// transport selected by the host. Replays return the original ID.
    pub async fn publish_contract_once_in_tx(
        &self,
        txn: &DatabaseTransaction,
        envelope: ContractEventEnvelope,
    ) -> std::result::Result<Uuid, ContractEventWriteOnceError> {
        self.transport()
            .map_err(|_| ContractEventWriteOnceError::Unavailable)?
            .write_contract_once_in_transaction(txn, envelope)
            .await
    }

    /// Publishes a sealed typed contract caused by one exact predecessor
    /// envelope and discards only the new typed envelope identity.
    pub async fn publish_contract_in_tx_with_causation<E>(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        causation_id: Uuid,
        event: E,
    ) -> Result<()>
    where
        E: EventContract,
    {
        self.publish_contract_in_tx_with_causation_and_envelope_id(
            txn,
            tenant_id,
            actor_id,
            causation_id,
            event,
        )
        .await
        .map(|_| ())
    }

    /// Publishes a sealed typed contract caused by one exact predecessor
    /// envelope and returns the typed envelope identity written by the same
    /// transaction.
    pub async fn publish_contract_in_tx_with_causation_and_envelope_id<E>(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        causation_id: Uuid,
        event: E,
    ) -> Result<Uuid>
    where
        E: EventContract,
    {
        let envelope =
            Self::build_contract_envelope(tenant_id, actor_id, Some(causation_id), event)?;
        self.write_contract_envelope_in_tx(txn, envelope).await
    }

    pub async fn publish(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> Result<()> {
        self.publish_with_envelope_id(tenant_id, actor_id, event)
            .await
            .map(|_| ())
    }

    pub async fn publish_with_envelope_id(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> Result<Uuid> {
        let envelope = Self::build_envelope(tenant_id, actor_id, event)?;
        let envelope_id = envelope.id;
        self.transport()?.publish(envelope).await?;
        Ok(envelope_id)
    }

    /// Validates a root event and assigns its envelope identity.
    pub fn build_envelope(
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> Result<EventEnvelope> {
        if tenant_id.is_nil() {
            return Err(Error::Validation("tenant_id must not be nil".to_string()));
        }
        validate_event(&event)?;
        let actor_id = actor_id.filter(|id| !id.is_nil());
        Ok(EventEnvelope::new(tenant_id, actor_id, event))
    }

    /// Encodes a typed contract and validates its tenant and causal identity.
    pub fn build_contract_envelope<E>(
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        causation_id: Option<Uuid>,
        event: E,
    ) -> Result<ContractEventEnvelope>
    where
        E: EventContract,
    {
        if tenant_id.is_nil() {
            return Err(Error::Validation("tenant_id must not be nil".to_string()));
        }
        if let Some(causation_id) = causation_id
            && causation_id.is_nil()
        {
            return Err(Error::Validation(
                "causation_id must not be nil".to_string(),
            ));
        }
        let event_type = event.event_type();
        let actor_id = actor_id.filter(|id| !id.is_nil());
        let envelope = match causation_id {
            Some(causation_id) => {
                ContractEventEnvelope::new_caused_by(tenant_id, actor_id, causation_id, event)
            }
            None => ContractEventEnvelope::new(tenant_id, actor_id, event),
        };
        envelope.map_err(|error| {
            tracing::error!(event_type, error = %error, "Event contract encoding failed");
            Error::Validation(format!("Event contract encoding failed: {error}"))
        })
    }

    async fn write_contract_envelope_in_tx(
        &self,
        txn: &DatabaseTransaction,
        envelope: ContractEventEnvelope,
    ) -> Result<Uuid> {
        let envelope_id = envelope.id();
        let transport = self.transport()?;
        if transport.supports_transactional_writes() {
            transport
                .write_contract_in_transaction(txn, envelope)
                .await?;
        } else {
            #[cfg(feature = "test-transport-fallback")]
            if self.allow_test_transport_fallback {
                transport.publish_contract(envelope).await?;
                return Ok(envelope_id);
            }
            return Err(transactional_transport_required(transport));
        }
        Ok(envelope_id)
    }
}

fn transactional_transport_required(transport: &dyn EventTransport) -> Error {
    Error::Validation(format!(
        "event transport does not support owner-transaction writes; configured reliability is {:?}",
        transport.reliability_level()
    ))
}

fn validate_event(event: &DomainEvent) -> Result<()> {
    event.validate().map_err(|e| {
        tracing::error!(
            event_type = event.event_type(),
            error = %e,
            "Event validation failed"
        );
        Error::Validation(format!("Event validation failed: {}", e))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::MemoryTransport;
    use rustok_events::LocalizedIndexRefreshEvent;
    use sea_orm::{Database, TransactionTrait};

    #[tokio::test]
    async fn strict_append_rejects_missing_and_nontransactional_writers() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        let tenant = Uuid::new_v4();
        let record = Uuid::new_v4();
        for writer in [
            TransactionalEventBus::read_only(),
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        ] {
            let error = writer
                .append_contract_in_tx(
                    &tx,
                    tenant,
                    None,
                    LocalizedIndexRefreshEvent {
                        module_slug: "product".into(),
                        entity_type: "product".into(),
                        record_id: record,
                        source_version: 1,
                    },
                )
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("writer")
                    || error.to_string().contains("owner-transaction")
            );
        }
        tx.rollback().await.unwrap();
    }
}
