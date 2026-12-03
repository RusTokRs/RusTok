use crate::transport::{ContractEventWriteOnceError, OutboxTransport};
use rustok_core::Result;
use rustok_core::events::TransactionalEventBus;
use rustok_events::{
    ContractEventEnvelope, DomainEvent, EventContract, EventEnvelope, ValidateEvent,
};
use sea_orm::DatabaseTransaction;
use uuid::Uuid;

/// Explicit Outbox writes for callers that still own an Outbox-only transaction.
pub struct OutboxEventWriter;

impl OutboxEventWriter {
    /// Publishes a validated registered root event through an owner transaction
    /// without requiring a separately configured transport handle.
    ///
    /// This is intended for domain helpers that receive only the active
    /// transaction. It preserves both `DomainEvent::validate()` and registered
    /// envelope/schema validation before inserting into the canonical outbox.
    pub async fn publish_root_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> Result<()> {
        Self::publish_root_in_tx_with_envelope_id(txn, tenant_id, actor_id, event)
            .await
            .map(|_| ())
    }

    /// Persists an already-created root envelope without changing its identity.
    /// The owner can return or reference the same envelope after the transaction commits.
    pub async fn publish_root_envelope_in_tx(
        txn: &DatabaseTransaction,
        envelope: EventEnvelope,
    ) -> Result<Uuid> {
        validate_event(&envelope.event)?;
        envelope
            .validate_registered_schema()
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        let envelope_id = envelope.id;
        OutboxTransport::write_envelope_in_tx(txn, envelope).await?;
        Ok(envelope_id)
    }

    /// Publishes a validated registered root event and returns the exact durable
    /// envelope identity written by the same owner transaction.
    pub async fn publish_root_in_tx_with_envelope_id(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: DomainEvent,
    ) -> Result<Uuid> {
        let envelope = TransactionalEventBus::build_envelope(tenant_id, actor_id, event)?;
        let envelope_id = envelope.id;
        OutboxTransport::write_envelope_in_tx(txn, envelope).await?;
        Ok(envelope_id)
    }

    /// Persists one fresh sealed fact on the caller's existing owner transaction.
    /// No broker IO, alternate queue, synthetic causation or write-once receipt is introduced.
    pub async fn publish_contract_direct_in_tx<E>(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: E,
    ) -> Result<()>
    where
        E: EventContract,
    {
        let envelope =
            TransactionalEventBus::build_contract_envelope(tenant_id, actor_id, None, event)?;
        OutboxTransport::write_contract_envelope_in_tx(txn, envelope).await
    }

    /// Publishes a sealed typed contract through an owner transaction that
    /// does not carry a separately composed transport handle.
    ///
    /// The typed envelope retains the exact predecessor envelope identity in
    /// `causation_id`. The canonical outbox row is written in the supplied
    /// transaction and its own envelope identity is returned for diagnostics.
    pub async fn publish_contract_direct_in_tx_with_causation_and_envelope_id<E>(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        causation_id: Uuid,
        event: E,
    ) -> Result<Uuid>
    where
        E: EventContract,
    {
        let envelope = TransactionalEventBus::build_contract_envelope(
            tenant_id,
            actor_id,
            Some(causation_id),
            event,
        )?;
        let envelope_id = envelope.id();
        OutboxTransport::write_contract_envelope_in_tx(txn, envelope).await?;
        Ok(envelope_id)
    }

    /// Writes one sealed typed contract exactly once using an existing owner
    /// identity as the canonical envelope UUID.
    ///
    /// The caller owns the transaction. Concurrent exact replays return the
    /// same envelope UUID; reuse of that UUID for different envelope scope or
    /// typed payload returns `Conflict`. Delivery remains owned by
    /// `OutboxRelay` after commit.
    pub async fn publish_contract_once_direct_in_tx_with_envelope_id<E>(
        txn: &DatabaseTransaction,
        envelope_id: Uuid,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        event: E,
    ) -> std::result::Result<Uuid, ContractEventWriteOnceError>
    where
        E: EventContract,
    {
        if envelope_id.is_nil() || tenant_id.is_nil() {
            return Err(ContractEventWriteOnceError::Unavailable);
        }
        let event_type = event.event_type();
        let actor_id = actor_id.filter(|id| !id.is_nil());
        let envelope =
            ContractEventEnvelope::new_with_envelope_id(envelope_id, tenant_id, actor_id, event)
                .map_err(|error| {
                    tracing::error!(
                        envelope_id = %envelope_id,
                        event_type,
                        error = %error,
                        "Canonical contract write-once envelope construction failed"
                    );
                    ContractEventWriteOnceError::Unavailable
                })?;

        OutboxTransport::write_contract_envelope_once_in_tx(txn, envelope).await
    }

    /// Writes one caused sealed contract exactly once using an existing owner
    /// identity as the canonical envelope UUID.
    ///
    /// Exact replay requires the same non-nil causal predecessor in addition to
    /// envelope scope and typed payload. Reusing the envelope UUID with another
    /// causation UUID is a conflict. Delivery still starts only after the owner
    /// transaction commits and remains owned by `OutboxRelay`.
    pub async fn publish_contract_once_direct_in_tx_with_envelope_id_and_causation<E>(
        txn: &DatabaseTransaction,
        envelope_id: Uuid,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        causation_id: Uuid,
        event: E,
    ) -> std::result::Result<Uuid, ContractEventWriteOnceError>
    where
        E: EventContract,
    {
        if envelope_id.is_nil() || tenant_id.is_nil() || causation_id.is_nil() {
            return Err(ContractEventWriteOnceError::Unavailable);
        }
        let event_type = event.event_type();
        let actor_id = actor_id.filter(|id| !id.is_nil());
        let envelope = ContractEventEnvelope::new_with_envelope_id_and_causation(
            envelope_id,
            tenant_id,
            actor_id,
            causation_id,
            event,
        )
        .map_err(|error| {
            tracing::error!(
                envelope_id = %envelope_id,
                causation_id = %causation_id,
                event_type,
                error = %error,
                "Canonical caused contract write-once envelope construction failed"
            );
            ContractEventWriteOnceError::Unavailable
        })?;

        OutboxTransport::write_contract_envelope_once_in_tx(txn, envelope).await
    }
}

fn validate_event(event: &DomainEvent) -> Result<()> {
    event.validate().map_err(|e| {
        tracing::error!(
            event_type = event.event_type(),
            error = %e,
            "Event validation failed"
        );
        rustok_core::Error::Validation(format!("Event validation failed: {}", e))
    })
}
