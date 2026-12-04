//! Canonical source facts on the actual owner transaction, never a journal replay publisher.
use rustok_core::events::{ContractEventWriteOnceError, TransactionalEventBus};
use rustok_events::{ContractEventEnvelope, InventorySourceEvent};
use sea_orm::DatabaseTransaction;
use uuid::Uuid;

use super::InventorySourceError as E;

pub(super) async fn changed(
    txn: &DatabaseTransaction,
    events: &TransactionalEventBus,
    tenant: Uuid,
    actor: Option<Uuid>,
    baseline_id: Uuid,
    variant_id: Uuid,
    source_version: i64,
    change_id: Uuid,
) -> Result<(), E> {
    if source_version <= 0 {
        return Err(E::StateUnverified);
    }
    let source_version = u64::try_from(source_version).map_err(|_| E::StateUnverified)?;
    publish(
        txn,
        events,
        tenant,
        actor,
        change_id,
        InventorySourceEvent::Changed {
            baseline_id,
            variant_id,
            source_version,
        },
    )
    .await
}

pub(super) async fn activated(
    txn: &DatabaseTransaction,
    events: &TransactionalEventBus,
    tenant: Uuid,
    actor: Option<Uuid>,
    baseline_id: Uuid,
) -> Result<(), E> {
    publish(
        txn,
        events,
        tenant,
        actor,
        baseline_id,
        InventorySourceEvent::BaselineActivated { baseline_id },
    )
    .await
}

async fn publish(
    txn: &DatabaseTransaction,
    events: &TransactionalEventBus,
    tenant: Uuid,
    actor: Option<Uuid>,
    envelope_id: Uuid,
    event: InventorySourceEvent,
) -> Result<(), E> {
    let envelope = ContractEventEnvelope::new_with_envelope_id(envelope_id, tenant, actor, event)
        .map_err(|_| E::StateUnverified)?;
    let saved = events
        .publish_contract_once_in_tx(txn, envelope)
        .await
        .map_err(|error| match error {
            ContractEventWriteOnceError::Conflict => E::StateUnverified,
            ContractEventWriteOnceError::Unavailable => E::PublicationUnavailable,
        })?;
    if saved != envelope_id {
        return Err(E::StateUnverified);
    }
    Ok(())
}
