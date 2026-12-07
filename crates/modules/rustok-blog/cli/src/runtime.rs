use rustok_cli_core::{CliCoreError, CliCoreResult};
use rustok_core::events::TransactionalEventBus;
use rustok_events_module::runtime_publisher;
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
    } else {
        runtime_publisher(host)
            .await
            .map_err(|error| CliCoreError::CommandFailed {
                message: format!("blog CLI cannot resolve the Events publisher: {error}"),
            })?
    };
    Ok((db, events))
}
