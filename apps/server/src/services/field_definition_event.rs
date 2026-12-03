use rustok_core::events::TransactionalEventWriter;
use rustok_core::field_schema::FlexError;
use rustok_events::EventEnvelope;
use sea_orm::DatabaseTransaction;

/// Persist a field-definition event in the same transaction as its owner write.
pub(crate) async fn persist(
    events: &dyn TransactionalEventWriter,
    transaction: &DatabaseTransaction,
    event: EventEnvelope,
) -> Result<(), FlexError> {
    let event_type = event.event_type.clone();
    events
        .write_event(transaction, event)
        .await
        .map_err(|error| {
            tracing::error!(%error, event_type, "Failed to persist field-definition event");
            FlexError::Database(format!("failed to persist field-definition event: {error}"))
        })
}
