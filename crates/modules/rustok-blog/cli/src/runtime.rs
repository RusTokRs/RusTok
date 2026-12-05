use std::sync::Arc;

use rustok_cli_core::{CliCoreError, CliCoreResult};
use rustok_core::events::TransactionalEventBus;
use rustok_iggy::postgres_journal::PostgresJournalTransport;
use rustok_outbox_storage::OutboxTransport;
use rustok_runtime::{RuntimeComposition, db_clone};
use sea_orm::DatabaseConnection;

pub(crate) async fn owner_resources(
    runtime: &RuntimeComposition,
    publishes_events: bool,
) -> CliCoreResult<(DatabaseConnection, TransactionalEventBus)> {
    let host = runtime
        .require_host()
        .map_err(|error| CliCoreError::CommandFailed {
            message: format!("blog CLI requires a database runtime: {error}"),
        })?;
    let db = db_clone(host);
    let events = if !publishes_events {
        TransactionalEventBus::read_only()
    } else if let Some(events) = host.shared_get::<TransactionalEventBus>() {
        events
    } else {
        match PostgresJournalTransport::from_bound_checkpoint(db.clone())
            .await
            .map_err(|error| CliCoreError::CommandFailed {
                message: format!("blog CLI cannot resolve the Events publisher: {error}"),
            })? {
            Some(journal) => TransactionalEventBus::new(Arc::new(journal)),
            None => TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
        }
    };
    Ok((db, events))
}
